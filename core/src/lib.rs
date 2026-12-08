//! Lõi Penta Store.
//!
//! - `Catalog`: danh mục `index.json` (cùng cấu trúc với `schema/index.schema.json`).
//! - `verify_catalog`: kiểm chữ ký ed25519 của danh mục trước khi tin nó.
//! - `sha256_hex` / `verify_file`: so mã SHA-256 của file tải về.
//! - `State`: app nào đã cài, bản nào; lưu ở `~/.local/share/penta-store/state.json`.
//! - `Installer`: cài và gỡ theo định dạng (Flatpak, pacman, compose, Hugging Face).
//! - `github`: lấy tên, mô tả, README thẳng từ link GitHub.
//! - `Catalog::search`: tìm không cần gõ dấu, xếp app khớp tên lên đầu, nhận cả link repo.

use anyhow::{bail, Context, Result};
use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

pub mod github;
pub use github::{Fetch, Release, RepoInfo};

/// Nhánh `main` của repo danh mục, đọc qua raw (không tốn lượt gọi API GitHub).
pub const DEFAULT_INDEX_URL: &str =
    "https://raw.githubusercontent.com/PenTaEcosystem/PentaStore/main/index.json";

// ---------- Danh mục ----------

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Catalog {
    pub schema: u32,
    pub updated: String,
    pub apps: Vec<App>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AppType {
    App,
    System,
    Suite,
    Agent,
    Model,
}

impl AppType {
    pub fn label(self) -> &'static str {
        match self {
            AppType::App => "App",
            AppType::System => "Hệ thống",
            AppType::Suite => "Bộ",
            AppType::Agent => "Agent",
            AppType::Model => "Mô hình AI",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Needs {
    None,
    Github,
    Huggingface,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Download {
    pub arch: String,
    pub format: String,
    pub url: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct App {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: AppType,
    #[serde(default)]
    pub summary: String,
    pub repo: String,
    pub license: String,
    pub version: String,
    pub needs: Needs,
    #[serde(default)]
    pub min_pentaos: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub downloads: Vec<Download>,
    // Trường hiển thị, không bắt buộc trong schema.
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub developer: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub official: bool,
    #[serde(default)]
    pub experimental: bool,
    // Lấy từ GitHub khi chạy (không nằm trong index.json).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub readme: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stars: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub topics: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<Release>,
    /// lần cuối repo có code mới (YYYY-MM-DD)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pushed: String,
    /// App không nằm trong danh mục có chữ ký: người dùng tự dán link, hoặc Store tự tìm thấy.
    #[serde(default)]
    pub linked: bool,
    /// Store tự tìm thấy trong tài khoản GitHub của PentaOS (không phải người dùng tự thêm).
    #[serde(default)]
    pub auto: bool,
}

impl App {
    /// `owner/repo` (viết thường) nếu app nằm trên GitHub.
    pub fn github_key(&self) -> Option<String> {
        github::repo_key(&self.repo)
    }

    /// Bổ sung thông tin từ GitHub. Chữ do danh mục viết sẵn (tiếng Việt, đã duyệt)
    /// được giữ; GitHub chỉ điền chỗ còn trống, cộng README, số sao và chủ đề.
    pub fn enrich(&mut self, info: &RepoInfo) {
        let fill = |field: &mut String, v: &str| {
            if field.trim().is_empty() && !v.trim().is_empty() {
                *field = v.trim().to_string();
            }
        };
        fill(&mut self.name, &info.name);
        fill(&mut self.summary, &info.summary());
        fill(&mut self.developer, &info.owner);
        fill(&mut self.description, &info.description);
        if self.license.trim().is_empty() || self.license == "Chưa có" {
            fill(&mut self.license, &info.license);
        }
        fill(&mut self.category, &info.language);
        self.readme = info.readme.clone();
        self.stars = Some(info.stars);
        self.topics = info.topics.clone();
        self.release = info.release.clone();
        self.pushed = info.pushed.clone();
        // App ngoài danh mục: phiên bản lấy theo bản phát hành mới nhất trên GitHub.
        // App trong danh mục giữ phiên bản đã ký, vì đó là bản Store cài được.
        if self.linked {
            if let Some(r) = &info.release {
                self.version = r.tag.trim_start_matches('v').to_string();
            }
        }
    }

    /// App mới dựng từ một repo GitHub người dùng dán vào.
    pub fn from_repo(info: &RepoInfo) -> App {
        let id = format!("gh-{}", info.full_name.to_lowercase().replace(['/', '.', '_'], "-"));
        let mut a = App {
            id,
            name: String::new(),
            kind: AppType::App,
            summary: String::new(),
            repo: if info.html_url.is_empty() { format!("https://github.com/{}", info.full_name) } else { info.html_url.clone() },
            license: String::new(),
            version: "latest".into(),
            needs: Needs::None,
            min_pentaos: None,
            permissions: vec![],
            downloads: vec![],
            category: String::new(),
            developer: String::new(),
            description: String::new(),
            icon: String::new(),
            official: false,
            experimental: false,
            readme: String::new(),
            stars: None,
            topics: vec![],
            release: None,
            pushed: String::new(),
            linked: true,
            auto: false,
        };
        a.enrich(info);
        if a.license.is_empty() {
            a.license = "Chưa rõ".into();
        }
        a
    }

    /// File tải về hợp với máy này (x86_64, aarch64) hoặc `any`.
    pub fn download_for(&self, arch: &str) -> Option<&Download> {
        self.downloads
            .iter()
            .find(|d| d.arch == arch)
            .or_else(|| self.downloads.iter().find(|d| d.arch == "any"))
    }
}

impl Catalog {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let c: Catalog = serde_json::from_slice(bytes).context("index.json không đúng định dạng")?;
        if c.schema != 1 {
            bail!("danh mục dùng schema {}, bản này chỉ hiểu schema 1", c.schema);
        }
        Ok(c)
    }

    pub fn get(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|a| a.id == id)
    }

    /// App có repo GitHub trùng link (so `owner/repo`, không phân biệt hoa thường).
    pub fn find_repo(&self, url: &str) -> Option<&App> {
        let key = github::repo_key(url).or_else(|| github::parse_repo(url).map(|(o, r)| format!("{}/{}", o.to_lowercase(), r.to_lowercase())))?;
        self.apps.iter().find(|a| a.github_key().as_deref() == Some(key.as_str()))
    }

    /// Tìm app, kết quả khớp nhất đứng đầu.
    ///
    /// - Không cần gõ dấu: "ghi chu" tìm ra "Ghi chú".
    /// - Mọi từ trong câu tìm đều phải có mặt (ở tên, mô tả, README, chủ đề…).
    /// - Điểm cao nhất cho trùng tên hoặc id, rồi tên bắt đầu bằng từ khóa, rồi từ có trong tên,
    ///   sau đó mới tới mô tả và README.
    /// - Dán link GitHub (hoặc `owner/repo`) thì ra đúng app của repo đó.
    pub fn search<'a>(&'a self, q: &str) -> Vec<&'a App> {
        let q = q.trim();
        if q.is_empty() {
            return self.apps.iter().collect();
        }
        if github::parse_repo(q).is_some() && (q.contains("github.com") || q.contains('/')) {
            return self.find_repo(q).into_iter().collect();
        }
        let mut scored: Vec<(i64, &App)> = self.apps.iter().filter_map(|a| score(a, q).map(|s| (s, a))).collect();
        // cùng điểm thì giữ thứ tự danh mục
        scored.sort_by_key(|x| std::cmp::Reverse(x.0));
        scored.into_iter().map(|(_, a)| a).collect()
    }
}

/// Chữ thường, bỏ dấu tiếng Việt (đ → d), ký tự lạ thành khoảng trắng.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().flat_map(char::to_lowercase) {
        out.push(fold_vi(ch));
    }
    out.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

fn fold_vi(c: char) -> char {
    const GROUPS: [(&str, char); 7] = [
        ("àáảãạăằắẳẵặâầấẩẫậ", 'a'),
        ("èéẻẽẹêềếểễệ", 'e'),
        ("ìíỉĩị", 'i'),
        ("òóỏõọôồốổỗộơờớởỡợ", 'o'),
        ("ùúủũụưừứửữự", 'u'),
        ("ỳýỷỹỵ", 'y'),
        ("đ", 'd'),
    ];
    GROUPS.iter().find(|(g, _)| g.contains(c)).map(|(_, b)| *b).unwrap_or(c)
}

/// Điểm khớp của một app với câu tìm; `None` nếu có từ không khớp.
fn score(a: &App, q: &str) -> Option<i64> {
    let q = normalize(q);
    if q.is_empty() {
        return Some(0);
    }
    let name = normalize(&a.name);
    let name_compact = name.replace(' ', "");
    let q_compact = q.replace(' ', "");
    let id = normalize(&a.id);
    let repo_name = a.repo.trim_end_matches('/').rsplit('/').next().map(normalize).unwrap_or_default();
    // các trường xếp theo độ quan trọng: (chữ đã chuẩn hóa, điểm mỗi từ khớp)
    let fields: [(String, i64); 7] = [
        (name.clone(), 60),
        (format!("{id} {repo_name}"), 40),
        (normalize(&a.topics.join(" ")), 25),
        (format!("{} {}", normalize(&a.category), normalize(a.kind.label())), 20),
        (normalize(&a.summary), 15),
        (normalize(&a.developer), 10),
        (format!("{} {}", normalize(&a.description), normalize(&a.readme)), 3),
    ];
    let mut total = 0i64;
    for word in q.split(' ') {
        let mut best = 0i64;
        for (text, w) in &fields {
            let whole = text.split(' ').any(|t| t == word);
            let prefix = text.split(' ').any(|t| t.starts_with(word));
            let hit = if whole { *w * 2 } else if prefix { *w + *w / 2 } else if text.contains(word) { *w } else { 0 };
            best = best.max(hit);
        }
        if best == 0 {
            return None; // mọi từ phải khớp
        }
        total += best;
    }
    // thưởng khi khớp cả cụm
    if name == q || name_compact == q_compact || id == q || repo_name == q {
        total += 1000;
    } else if name.starts_with(&q) || name_compact.starts_with(&q_compact) {
        total += 500;
    } else if name.contains(&q) {
        total += 300;
    } else if normalize(&a.summary).contains(&q) || normalize(&a.category).contains(&q) {
        total += 80;
    }
    if a.official {
        total += 5;
    }
    Some(total)
}

// ---------- Chữ ký và mã kiểm tra ----------

/// Kiểm chữ ký ed25519 (base64, tách rời) của `index.json`.
pub fn verify_catalog(index: &[u8], signature_b64: &str, public_key: &[u8; 32]) -> Result<()> {
    let key = VerifyingKey::from_bytes(public_key).context("khóa công khai không hợp lệ")?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(signature_b64.trim())
        .context("chữ ký không phải base64")?;
    let sig = Signature::from_slice(&raw).context("chữ ký sai độ dài")?;
    key.verify(index, &sig).context("chữ ký danh mục KHÔNG khớp: từ chối dùng danh mục này")?;
    Ok(())
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn verify_file(path: &Path, expected: &str) -> Result<()> {
    let mut f = std::fs::File::open(path).with_context(|| format!("không mở được {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !got.eq_ignore_ascii_case(expected) {
        bail!("SHA-256 không khớp: mong đợi {expected}, nhận được {got}");
    }
    Ok(())
}

// ---------- Tải danh mục ----------

/// Tải `index.json` và `index.json.sig`, kiểm chữ ký rồi mới trả danh mục.
pub fn fetch_catalog(url: &str, public_key: &[u8; 32]) -> Result<Catalog> {
    let get = |u: &str| -> Result<Vec<u8>> {
        let mut out = Vec::new();
        ureq::get(u)
            .call()
            .with_context(|| format!("không tải được {u}"))?
            .into_reader()
            .take(16 * 1024 * 1024)
            .read_to_end(&mut out)?;
        Ok(out)
    };
    let index = get(url)?;
    let sig = String::from_utf8(get(&format!("{url}.sig"))?)?;
    verify_catalog(&index, &sig, public_key)?;
    Catalog::parse(&index)
}

// ---------- Trạng thái máy ----------

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub struct State {
    /// id app -> phiên bản đang cài
    pub installed: BTreeMap<String, String>,
}

impl State {
    pub fn path() -> PathBuf {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("penta-store")
            .join("state.json")
    }

    pub fn load() -> Self {
        std::fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let p = Self::path();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&p, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }

    pub fn has_update(&self, app: &App) -> bool {
        matches!(self.installed.get(&app.id), Some(v) if v != &app.version && app.version != "latest")
    }
}

// ---------- Cài đặt ----------

/// Câu lệnh sẽ chạy để cài một file, theo định dạng. Tách riêng để test và để
/// giao diện hiện cho người dùng xem trước khi xác nhận.
pub fn install_command(format: &str, file: &Path, app_id: &str) -> Result<Vec<String>> {
    let f = file.display().to_string();
    Ok(match format {
        "flatpak" => vec!["flatpak".into(), "install".into(), "--user".into(), "-y".into(), f],
        // pacman cần quyền root: hỏi qua polkit, không tự nâng quyền.
        "pacman" => vec!["pkexec".into(), "pacman".into(), "-U".into(), "--noconfirm".into(), f],
        "compose" => vec!["podman".into(), "compose".into(), "-f".into(), f, "-p".into(), app_id.into(), "up".into(), "-d".into()],
        "hf-model" => vec!["hf".into(), "download".into(), app_id.into()],
        other => bail!("chưa hỗ trợ định dạng {other}"),
    })
}

pub fn uninstall_command(format: &str, app_id: &str) -> Result<Vec<String>> {
    Ok(match format {
        "flatpak" => vec!["flatpak".into(), "uninstall".into(), "--user".into(), "-y".into(), app_id.into()],
        "pacman" => vec!["pkexec".into(), "pacman".into(), "-R".into(), "--noconfirm".into(), app_id.into()],
        // Gỡ bộ dịch vụ nhưng GIỮ dữ liệu (không có -v).
        "compose" => vec!["podman".into(), "compose".into(), "-p".into(), app_id.into(), "down".into()],
        other => bail!("chưa hỗ trợ gỡ định dạng {other}"),
    })
}

/// Tải file về thư mục cache, báo tiến độ (0.0–1.0), rồi so SHA-256.
pub fn download(dl: &Download, dest: &Path, mut progress: impl FnMut(f32)) -> Result<()> {
    let resp = ureq::get(&dl.url).call().with_context(|| format!("không tải được {}", dl.url))?;
    let total: u64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = std::fs::File::create(dest)?;
    let mut r = resp.into_reader();
    let mut buf = [0u8; 64 * 1024];
    let mut done: u64 = 0;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut out, &buf[..n])?;
        done += n as u64;
        if total > 0 {
            progress(done as f32 / total as f32);
        }
    }
    verify_file(dest, &dl.sha256)
}

pub fn run(cmd: &[String]) -> Result<()> {
    let status = Command::new(&cmd[0]).args(&cmd[1..]).status().with_context(|| format!("không chạy được {}", cmd[0]))?;
    if !status.success() {
        bail!("{} kết thúc với lỗi {status}", cmd.join(" "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const SAMPLE: &str = r#"{"schema":1,"updated":"2026-12-07T00:00:00Z","apps":[
      {"id":"pentapen","name":"PentaPen","type":"app","summary":"Ghi chú tay","repo":"https://github.com/PenTaEcosystem/PentaPen",
       "license":"GPL-3.0","version":"0.20.2","needs":"none","downloads":[{"arch":"x86_64","format":"flatpak","url":"https://x","sha256":"00"}]},
      {"id":"business","name":"Penta Business","type":"suite","repo":"https://github.com/PenTaEcosystem/PentaBusiness",
       "license":"MIT","version":"26.12","needs":"github"}]}"#;

    #[test]
    fn parses_and_searches() {
        let c = Catalog::parse(SAMPLE.as_bytes()).unwrap();
        assert_eq!(c.apps.len(), 2);
        assert_eq!(c.get("business").unwrap().needs, Needs::Github);
        assert_eq!(c.search("ghi chú").len(), 1);
        assert_eq!(c.search("GHI CHU")[0].id, "pentapen"); // không dấu, không phân biệt hoa thường
        assert_eq!(c.get("pentapen").unwrap().download_for("x86_64").unwrap().format, "flatpak");
    }

    #[test]
    fn search_ranks_exact_product_first() {
        let c = Catalog::parse(include_bytes!("../../data/demo-index.json")).unwrap();
        let top = |q: &str| c.search(q).first().map(|a| a.id.clone()).unwrap_or_default();
        assert_eq!(top("pentapen"), "pentapen");
        assert_eq!(top("Penta Pen"), "pentapen");
        assert_eq!(top("penta business"), "business");
        assert_eq!(top("business"), "business");
        assert_eq!(top("sally"), "sally");
        assert_eq!(top("bien ban hop"), "sally");
        assert_eq!(top("llama"), "llama");
        assert_eq!(top("qwen"), "qwen");
        assert_eq!(top("crew"), "crewai");
        assert_eq!(top("anything"), "anythingllm");
        // mọi app có "penta" ở đầu tên đứng trên app chỉ nhắc tới "penta" ở chỗ khác
        let r = c.search("penta");
        let is_penta = |a: &App| normalize(&a.name).starts_with("penta");
        let n = r.iter().take_while(|a| is_penta(a)).count();
        assert!(n >= 5 && !r[n..].iter().any(|a| is_penta(a)), "{:?}", r.iter().map(|a| &a.id).collect::<Vec<_>>());
        // dán link repo
        assert_eq!(c.search("https://github.com/PenTaEcosystem/Sally")[0].id, "sally");
        assert_eq!(c.search("github.com/pentaecosystem/pentapen.git")[0].id, "pentapen");
        assert_eq!(c.search("crewAIInc/crewAI")[0].id, "crewai");
        assert!(c.search("https://github.com/khong/co-trong-danh-muc").is_empty());
        // mọi từ phải khớp
        assert!(c.search("pentapen llama").is_empty());
        assert!(c.search("xyz123").is_empty());
    }

    #[test]
    fn enrich_keeps_catalog_text() {
        let c = Catalog::parse(SAMPLE.as_bytes()).unwrap();
        let mut a = c.get("business").unwrap().clone();
        let info = RepoInfo {
            full_name: "PenTaEcosystem/PentaBusiness".into(),
            name: "PentaBusiness".into(),
            owner: "PenTaEcosystem".into(),
            description: "Business suite".into(),
            stars: 42,
            topics: vec!["erp".into()],
            readme: "Hướng dẫn cài".into(),
            ..Default::default()
        };
        a.enrich(&info);
        assert_eq!(a.name, "Penta Business"); // giữ tên của danh mục
        assert_eq!(a.summary, "Business suite"); // danh mục bỏ trống nên lấy của GitHub
        assert_eq!((a.stars, a.readme.as_str()), (Some(42), "Hướng dẫn cài"));
        let mut c2 = c.clone();
        c2.apps[1] = a;
        assert_eq!(c2.search("erp")[0].id, "business"); // tìm được theo chủ đề GitHub
        let n = App::from_repo(&info);
        assert_eq!((n.id.as_str(), n.name.as_str(), n.linked), ("gh-pentaecosystem-pentabusiness", "PentaBusiness", true));
    }

    #[test]
    fn rejects_unknown_schema() {
        assert!(Catalog::parse(br#"{"schema":2,"updated":"x","apps":[]}"#).is_err());
    }

    #[test]
    fn signature_ok_and_tampered() {
        let key = SigningKey::generate(&mut rand::rngs::OsRng);
        let sig = base64::engine::general_purpose::STANDARD.encode(key.sign(SAMPLE.as_bytes()).to_bytes());
        let pk = key.verifying_key().to_bytes();
        assert!(verify_catalog(SAMPLE.as_bytes(), &sig, &pk).is_ok());
        let tampered = SAMPLE.replace("0.20.2", "9.9.9");
        assert!(verify_catalog(tampered.as_bytes(), &sig, &pk).is_err());
    }

    #[test]
    fn sha256_known_value() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn update_detection() {
        let c = Catalog::parse(SAMPLE.as_bytes()).unwrap();
        let mut s = State::default();
        s.installed.insert("pentapen".into(), "0.20.1".into());
        assert!(s.has_update(c.get("pentapen").unwrap()));
        s.installed.insert("pentapen".into(), "0.20.2".into());
        assert!(!s.has_update(c.get("pentapen").unwrap()));
    }

    #[test]
    fn commands_never_delete_data() {
        let down = uninstall_command("compose", "business").unwrap();
        assert!(!down.iter().any(|a| a == "-v" || a == "--volumes"));
        assert_eq!(install_command("pacman", Path::new("/tmp/x.pkg.tar.zst"), "x").unwrap()[0], "pkexec");
        assert!(install_command("exe", Path::new("x"), "x").is_err());
    }
}
