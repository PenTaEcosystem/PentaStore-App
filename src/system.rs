//! Trạng thái app trên máy và các việc mở, cài, khởi động.
use crate::catalog::{Action, App};
use anyhow::{bail, Context, Result};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Không có trên máy
    Missing,
    /// Có trên máy, mở được ngay
    Ready,
    /// Đã cài nhưng dịch vụ đang dừng
    Stopped,
    /// Đã cài và có bản mới
    Update,
    /// App chỉ giới thiệu, không theo dõi được trên máy
    Unknown,
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

pub fn penta_suite() -> Option<PathBuf> {
    Some(home().join(".local/bin/penta-suite")).filter(|p| p.exists())
}

/// Bộ cài app Frappe, nhúng sẵn để máy nào có Store cũng cài được.
const PENTA_FRAPPE: &str = include_str!("../scripts/penta-frappe");

/// Đường dẫn `penta-frappe`; ghi bản nhúng ra nếu máy chưa có hoặc đang là bản khác.
/// Symlink là bản người dùng tự trỏ tới nên giữ nguyên.
fn penta_frappe(bin: &Path) -> Result<PathBuf> {
    let path = bin.join("penta-frappe");
    let linked = path.is_symlink() && path.exists();
    if !linked && std::fs::read_to_string(&path).ok().as_deref() != Some(PENTA_FRAPPE) {
        std::fs::create_dir_all(bin)?;
        let tmp = bin.join(".penta-frappe.moi");
        std::fs::write(&tmp, PENTA_FRAPPE)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(path)
}

fn frappe_bin() -> Result<PathBuf> {
    penta_frappe(&home().join(".local/bin")).context("không ghi được ~/.local/bin/penta-frappe")
}

/// App đã cài vào máy chủ Frappe, mỗi dòng một app.
fn frappe_has(app: &str) -> bool {
    let text = std::fs::read_to_string(home().join(".local/share/penta/frappe/installed")).unwrap_or_default();
    text.lines().any(|l| l.trim() == app)
}

/// Các phần của Penta Business đã cài ("2026-12-08 erpnext,chatwoot").
fn installed_parts() -> Vec<String> {
    let text = std::fs::read_to_string(home().join(".local/share/penta/suites/business/installed")).unwrap_or_default();
    parse_parts(&text)
}

fn parse_parts(text: &str) -> Vec<String> {
    text.split_whitespace().nth(1).map(|p| p.split(',').map(String::from).collect()).unwrap_or_default()
}

/// Phần đã cài cộng phần muốn thêm: `penta-suite add` ghi lại cả danh sách nên phải truyền đủ.
fn merge_parts(have: &[String], want: &[String]) -> String {
    let mut all = have.to_vec();
    all.extend(want.iter().filter(|w| !have.contains(w)).cloned());
    all.join(",")
}

fn has_desktop(id: &str) -> bool {
    let h = home();
    [
        h.join(".local/share/applications"),
        h.join(".local/share/flatpak/exports/share/applications"),
        "/var/lib/flatpak/exports/share/applications".into(),
        "/usr/local/share/applications".into(),
        "/usr/share/applications".into(),
    ]
    .iter()
    .any(|d| d.join(format!("{id}.desktop")).exists())
}

fn port(url: &str) -> Option<u16> {
    url.split("://").nth(1)?.split('/').next()?.rsplit(':').next()?.parse().ok()
}

fn port_open(url: &str) -> bool {
    port(url).is_some_and(|p| {
        TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], p)), Duration::from_millis(200)).is_ok()
    })
}

pub fn status(app: &App) -> Status {
    match &app.action {
        Action::Link => Status::Unknown,
        Action::Desktop { id } if has_desktop(id) => Status::Ready,
        Action::Desktop { .. } => Status::Missing,
        Action::Frappe { app, .. } if !frappe_has(app) => Status::Missing,
        Action::Frappe { url, .. } if port_open(url) => Status::Ready,
        Action::Frappe { .. } => Status::Stopped,
        Action::Suite { parts, url } => {
            let have = installed_parts();
            if !parts.iter().any(|p| have.contains(p)) {
                Status::Missing
            } else if app.id == "business" && home().join(".cache/penta-suite/business.update").exists() {
                Status::Update
            } else if port_open(url) {
                Status::Ready
            } else {
                Status::Stopped
            }
        }
    }
}

fn spawn(cmd: &mut Command) -> Result<()> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    // chờ ở luồng riêng để không để lại tiến trình zombie
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn open_url(url: &str) -> Result<()> {
    if !url.starts_with("https://") && !url.starts_with("http://localhost") && !url.starts_with("http://127.0.0.1") {
        bail!("link không hợp lệ: {url}");
    }
    spawn(Command::new("xdg-open").arg(url)).context("không mở được trình duyệt")
}

pub fn launch_desktop(id: &str) -> Result<()> {
    spawn(Command::new("gtk-launch").arg(id)).with_context(|| format!("không mở được {id}"))
}

/// Cài (hoặc cập nhật) các phần của Penta Business trong Konsole. Chặn tới khi xong.
pub fn suite_add(parts: &[String], progress: impl Fn(String)) -> Result<()> {
    let have = installed_parts();
    let bin = penta_suite().context("máy chưa có penta-suite")?;
    let args = format!("add business --with {}", merge_parts(&have, parts));
    run_in_konsole(bin, "Penta Business", &args, ".cache/penta-suite/business.progress", "~/.cache/penta-suite/business.log", progress)
}

/// Clone mã về ~/Frappe/<app> rồi mở AI trong Konsole để deploy. Chặn tới khi đóng cửa sổ.
pub fn frappe_add(app: &str, progress: impl Fn(String)) -> Result<()> {
    let bin = frappe_bin()?;
    run_in_konsole(bin, "Frappe", &format!("ai {app}"), ".cache/penta-frappe/progress", "~/.cache/penta-frappe/install.log", progress)
}

/// Gỡ app khỏi máy chủ Frappe, kèm image và bộ nhớ đệm. Store đã hỏi người dùng nên truyền --yes.
pub fn frappe_remove(app: &str, progress: impl Fn(String)) -> Result<()> {
    let bin = frappe_bin()?;
    run_in_konsole(bin, "Frappe", &format!("remove {app} --yes"), ".cache/penta-frappe/progress", "~/.cache/penta-frappe/install.log", progress)
}

pub fn frappe_start() -> Result<()> {
    konsole(frappe_bin()?, "Frappe", "start", || {})
}

fn run_in_konsole(bin: PathBuf, title: &str, args: &str, file: &str, log: &str, progress: impl Fn(String)) -> Result<()> {
    let file = home().join(file);
    let _ = std::fs::remove_file(&file);
    konsole(bin, title, args, || {
        let line = std::fs::read_to_string(&file).unwrap_or_default();
        if let Some((pct, what)) = line.trim().split_once('|').filter(|(p, _)| *p != "err") {
            progress(format!("{pct}% · {what}"));
        }
    })?;
    let line = std::fs::read_to_string(&file).unwrap_or_default();
    if let Some(err) = line.strip_prefix("err|") {
        bail!("{} (nhật ký: {log})", err.trim());
    }
    if !line.starts_with("100|") {
        bail!("cửa sổ bị đóng trước khi xong");
    }
    Ok(())
}

pub fn suite_start() -> Result<()> {
    konsole(penta_suite().context("máy chưa có penta-suite")?, "Penta Business", "start business", || {})
}

/// CRM thoại chạy bằng systemd, `penta-suite start` không bật nó.
pub fn crm_start() -> Result<()> {
    let env = home().join(".local/share/penta/suites/business/src/apps/crm/.env");
    if !has_key(&std::fs::read_to_string(&env).unwrap_or_default(), "GEMINI_API_KEY") {
        bail!("chưa có khóa Gemini. Điền GEMINI_API_KEY vào {} rồi bấm lại", env.display());
    }
    let out = Command::new("systemctl").args(["--user", "start", "penta-crm"]).output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

fn has_key(env: &str, key: &str) -> bool {
    env.lines().filter_map(|l| l.split_once('=')).any(|(k, v)| k.trim() == key && !v.trim().trim_matches('"').is_empty())
}

fn konsole(bin: PathBuf, title: &str, args: &str, tick: impl Fn()) -> Result<()> {
    let script = format!("\"$0\" {args}; echo; read -rp 'Nhấn Enter để đóng cửa sổ này...'");
    let mut child = Command::new("konsole")
        .args(["--nofork", "--hide-menubar", "-p", &format!("tabtitle={title}"), "-e", "bash", "-lc", &script])
        .arg(bin)
        .spawn()
        .context("không mở được Konsole")?;
    while child.try_wait()?.is_none() {
        tick();
        std::thread::sleep(Duration::from_millis(800));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn them_phan_moi_khong_lam_mat_phan_cu() {
        let have = parse_parts("2026-12-08 erpnext,chatwoot\n");
        assert_eq!(have, ["erpnext", "chatwoot"]);
        assert_eq!(merge_parts(&have, &["crm".into(), "erpnext".into()]), "erpnext,chatwoot,crm");
        assert!(parse_parts("").is_empty());
    }

    #[test]
    fn khoa_trong_thi_coi_nhu_chua_co() {
        assert!(!has_key("GEMINI_API_KEY=\nX=1", "GEMINI_API_KEY"));
        assert!(!has_key("", "GEMINI_API_KEY"));
        assert!(has_key("X=1\nGEMINI_API_KEY=abc", "GEMINI_API_KEY"));
    }

    #[test]
    fn bo_cai_frappe_di_kem_store() {
        let dir = std::env::temp_dir().join(format!("penta-frappe-test-{}", std::process::id()));
        let path = penta_frappe(&dir).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o755);
        std::fs::write(&path, "bản cũ").unwrap();
        penta_frappe(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), PENTA_FRAPPE);

        // bản người dùng tự trỏ tới thì không ghi đè
        let own = dir.join("cua-toi");
        std::fs::write(&own, "của tôi").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&own, &path).unwrap();
        penta_frappe(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "của tôi");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bo_cai_biet_moi_app_frappe() {
        for a in &crate::catalog::Kind::Frappe.catalog().apps {
            let Action::Frappe { app, .. } = &a.action else { continue };
            assert!(PENTA_FRAPPE.lines().any(|l| l.starts_with(&format!("{app}|"))), "{app}: penta-frappe không biết app này");
        }
    }

    #[test]
    fn doc_cong_tu_url() {
        assert_eq!(port("http://localhost:8080/app/hr"), Some(8080));
        assert_eq!(port("http://127.0.0.1:8787"), Some(8787));
        assert_eq!(port("https://frappe.io"), None);
    }
}
