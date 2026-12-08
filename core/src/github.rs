//! Lấy thông tin app thẳng từ GitHub: tên, mô tả, giấy phép, số sao, chủ đề, README,
//! bản phát hành mới nhất; và tự tìm repo mới của các tài khoản PentaOS.
//!
//! Luôn mới mà không tốn lượt gọi: mỗi câu trả lời của GitHub được lưu kèm ETag ở
//! `~/.local/share/penta-store/github-http.json`. Lần sau Store hỏi lại kèm ETag; dữ liệu
//! không đổi thì GitHub trả 304 (không gửi lại nội dung, và không tính lượt khi có token).
//!
//! Không đăng nhập: GitHub cho 60 lượt gọi/giờ. Có `GITHUB_TOKEN`, `GH_TOKEN` hoặc
//! `gh auth login` thì dùng token đó (5.000 lượt/giờ, đọc được cả repo riêng).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const API: &str = "https://api.github.com";
/// README dài thì chỉ giữ phần đầu cho giao diện.
const README_MAX_CHARS: usize = 6000;
/// Ghi chú phát hành dài thì chỉ giữ phần đầu.
const NOTES_MAX_CHARS: usize = 1500;
/// Repo có chủ đề này thì không tự lên Store.
pub const HIDE_TOPIC: &str = "penta-store-hide";

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Release {
    pub tag: String,
    pub name: String,
    /// ngày phát hành, dạng YYYY-MM-DD
    pub date: String,
    /// ghi chú phát hành, đã đổi sang chữ thường
    pub notes: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct RepoInfo {
    /// `owner/repo`, đúng chữ hoa thường như trên GitHub
    pub full_name: String,
    pub name: String,
    pub owner: String,
    pub description: String,
    pub license: String,
    pub stars: u64,
    pub topics: Vec<String>,
    pub language: String,
    pub homepage: String,
    pub html_url: String,
    pub default_branch: String,
    /// lần cuối có code mới, dạng YYYY-MM-DD
    pub pushed: String,
    /// README đã đổi từ Markdown sang chữ thường để hiển thị
    pub readme: String,
    pub release: Option<Release>,
}

impl RepoInfo {
    /// Câu tóm tắt: mô tả của repo, không có thì đoạn đầu của README.
    pub fn summary(&self) -> String {
        if !self.description.trim().is_empty() {
            return self.description.trim().to_string();
        }
        readme_summary(&self.readme)
    }
}

/// Tách `owner/repo` từ link GitHub hoặc chuỗi `owner/repo`.
/// Nhận: `https://github.com/a/b`, `github.com/a/b.git`, `git@github.com:a/b`,
/// `https://github.com/a/b/tree/main/x`, `a/b`.
pub fn parse_repo(input: &str) -> Option<(String, String)> {
    let s = input.trim().trim_end_matches('/');
    let rest = if let Some(i) = s.find("github.com") {
        s[i + "github.com".len()..].trim_start_matches([':', '/'])
    } else if s.contains("://") || s.contains(' ') || s.matches('/').count() != 1 {
        return None;
    } else {
        s
    };
    let mut it = rest.split('/');
    let owner = it.next()?.trim();
    let repo = it.next()?.trim().trim_end_matches(".git");
    let ok = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if ok(owner) && ok(repo) {
        Some((owner.to_string(), repo.to_string()))
    } else {
        None
    }
}

/// Link repo có phải GitHub không, và là repo nào (`owner/repo` viết thường để so).
pub fn repo_key(url: &str) -> Option<String> {
    if !url.contains("github.com") {
        return None;
    }
    parse_repo(url).map(|(o, r)| format!("{}/{}", o.to_lowercase(), r.to_lowercase()))
}

// ---------- Token ----------

/// Token GitHub nếu máy có: biến môi trường, hoặc `gh auth token`. Chỉ hỏi một lần.
pub fn token() -> Option<String> {
    static TOKEN: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    TOKEN.get_or_init(find_token).clone()
}

fn find_token() -> Option<String> {
    for var in ["GITHUB_TOKEN", "GH_TOKEN"] {
        if let Ok(t) = std::env::var(var) {
            if !t.trim().is_empty() {
                return Some(t.trim().to_string());
            }
        }
    }
    let mut cmd = Command::new("gh");
    cmd.args(["auth", "token"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // không bật cửa sổ đen
    }
    let out = cmd.output().ok()?;
    let t = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !t.is_empty()).then_some(t)
}

// ---------- Bộ đệm HTTP (ETag) ----------

/// Cách lấy dữ liệu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetch {
    /// Chỉ đọc bộ đệm, không gọi mạng (để hiện ngay lúc mở Store).
    CacheOnly,
    /// Hỏi lại GitHub kèm ETag; không đổi thì dùng bản đệm.
    Revalidate,
}

#[derive(Clone, Deserialize, Serialize)]
struct Entry {
    etag: String,
    /// 200 hoặc 404 (nhớ cả "không có", vd. repo chưa có bản phát hành)
    status: u16,
    body: String,
    at: u64,
}

#[derive(Default, Deserialize, Serialize)]
struct HttpCache {
    entries: BTreeMap<String, Entry>,
}

static CACHE: Mutex<Option<HttpCache>> = Mutex::new(None);

fn cache_path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("penta-store")
        .join("github-http.json")
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn with_cache<T>(f: impl FnOnce(&mut HttpCache) -> T) -> T {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(|| {
        std::fs::read(cache_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    });
    f(cache)
}

fn save_entry(url: &str, e: Entry) {
    with_cache(|c| {
        c.entries.insert(url.to_string(), e);
        let p = cache_path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&p, serde_json::to_vec(c).unwrap_or_default());
    });
}

fn from_entry(e: &Entry) -> Option<String> {
    (e.status == 200).then(|| e.body.clone())
}

/// GET một địa chỉ của GitHub. `Ok(None)` nghĩa là GitHub trả 404.
fn get(url: &str, accept: &str, token: Option<&str>, mode: Fetch) -> Result<Option<String>> {
    let cached = with_cache(|c| c.entries.get(url).cloned());
    if mode == Fetch::CacheOnly {
        return cached.map(|e| from_entry(&e)).ok_or_else(|| anyhow::anyhow!("chưa có trong bộ đệm"));
    }
    let mut req = ureq::get(url)
        .timeout(Duration::from_secs(15))
        .set("User-Agent", "PentaStore")
        .set("Accept", accept)
        .set("X-GitHub-Api-Version", "2022-11-28");
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    if let Some(e) = cached.as_ref().filter(|e| !e.etag.is_empty()) {
        req = req.set("If-None-Match", &e.etag);
    }
    let result = match req.call() {
        Ok(resp) if resp.status() == 304 => None,
        Ok(resp) => {
            let etag = resp.header("etag").unwrap_or("").to_string();
            let mut body = String::new();
            resp.into_reader().take(4 * 1024 * 1024).read_to_string(&mut body)?;
            Some(Entry { etag, status: 200, body, at: now() })
        }
        Err(ureq::Error::Status(304, _)) => None,
        Err(ureq::Error::Status(404, r)) => {
            Some(Entry { etag: r.header("etag").unwrap_or("").to_string(), status: 404, body: String::new(), at: now() })
        }
        Err(e) => {
            // mạng lỗi hoặc hết lượt: dùng bản đệm nếu có
            if let Some(c) = &cached {
                return Ok(from_entry(c));
            }
            return Err(match e {
                ureq::Error::Status(403 | 429, r) if r.header("x-ratelimit-remaining") == Some("0") => {
                    anyhow::anyhow!("GitHub tạm hết lượt gọi cho máy này (60 lượt/giờ khi chưa đăng nhập), thử lại sau")
                }
                ureq::Error::Status(code, _) => anyhow::anyhow!("GitHub trả lỗi {code}"),
                e => anyhow::Error::new(e).context("không kết nối được GitHub"),
            });
        }
    };
    match result {
        Some(entry) => {
            let out = from_entry(&entry);
            save_entry(url, entry);
            Ok(out)
        }
        None => {
            // 304: nội dung không đổi
            let mut e = cached.ok_or_else(|| anyhow::anyhow!("GitHub trả 304 nhưng bộ đệm trống"))?;
            e.at = now();
            let out = from_entry(&e);
            save_entry(url, e);
            Ok(out)
        }
    }
}

// ---------- Dữ liệu GitHub ----------

#[derive(Deserialize)]
struct ApiRepo {
    full_name: String,
    name: String,
    owner: ApiOwner,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    license: Option<ApiLicense>,
    #[serde(default)]
    stargazers_count: u64,
    #[serde(default)]
    topics: Vec<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    homepage: Option<String>,
    html_url: String,
    #[serde(default)]
    default_branch: String,
    #[serde(default)]
    pushed_at: Option<String>,
    #[serde(default)]
    fork: bool,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    private: bool,
}
#[derive(Deserialize)]
struct ApiOwner {
    login: String,
}
#[derive(Deserialize)]
struct ApiLicense {
    #[serde(default)]
    spdx_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}
#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
}

fn day(iso: Option<&str>) -> String {
    iso.and_then(|s| s.get(..10)).unwrap_or("").to_string()
}

/// Đổi JSON "bản phát hành mới nhất" của GitHub sang `Release`.
pub fn parse_release(json: &str) -> Option<Release> {
    let r: ApiRelease = serde_json::from_str(json).ok()?;
    let mut notes = markdown_to_text(r.body.as_deref().unwrap_or(""));
    if notes.chars().count() > NOTES_MAX_CHARS {
        notes = format!("{}…", notes.chars().take(NOTES_MAX_CHARS).collect::<String>().trim_end());
    }
    Some(Release {
        name: r.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| r.tag_name.clone()),
        tag: r.tag_name,
        date: day(r.published_at.as_deref()),
        notes,
        url: r.html_url,
    })
}

/// Thông tin một repo: dữ liệu repo, README và bản phát hành mới nhất.
pub fn fetch_repo(owner: &str, repo: &str, token: Option<&str>, mode: Fetch) -> Result<RepoInfo> {
    let base = format!("{API}/repos/{owner}/{repo}");
    let json = get(&base, "application/vnd.github+json", token, mode)?
        .ok_or_else(|| anyhow::anyhow!("không thấy repo (sai link, hoặc repo riêng cần đăng nhập GitHub)"))?;
    let r: ApiRepo = serde_json::from_str(&json).context("GitHub trả dữ liệu lạ")?;
    // Repo chưa có README hay bản phát hành vẫn hiển thị được.
    let readme = get(&format!("{base}/readme"), "application/vnd.github.raw", token, mode)
        .ok()
        .flatten()
        .map(|md| markdown_to_text(&md))
        .unwrap_or_default();
    let release = get(&format!("{base}/releases/latest"), "application/vnd.github+json", token, mode)
        .ok()
        .flatten()
        .and_then(|j| parse_release(&j));
    let license = r
        .license
        .and_then(|l| l.spdx_id.filter(|s| s != "NOASSERTION").or(l.name))
        .unwrap_or_default();
    Ok(RepoInfo {
        full_name: r.full_name,
        name: r.name,
        owner: r.owner.login,
        description: r.description.unwrap_or_default(),
        license,
        stars: r.stargazers_count,
        topics: r.topics,
        language: r.language.unwrap_or_default(),
        homepage: r.homepage.unwrap_or_default(),
        html_url: r.html_url,
        default_branch: r.default_branch,
        pushed: day(r.pushed_at.as_deref()),
        readme,
        release,
    })
}

/// Thông tin repo theo link GitHub.
pub fn repo_info(url: &str, token: Option<&str>, mode: Fetch) -> Result<RepoInfo> {
    let (owner, repo) = parse_repo(url).ok_or_else(|| anyhow::anyhow!("không phải link GitHub: {url}"))?;
    fetch_repo(&owner, &repo, token, mode)
}

/// Mọi repo của một tài khoản GitHub (tổ chức hoặc cá nhân) nên có mặt trên Store:
/// bỏ fork, repo lưu trữ (archived), repo hồ sơ trùng tên tài khoản, repo có chủ đề
/// `penta-store-hide`, và những repo trong `skip` (vd. chính repo PentaStore).
/// Trả về link repo.
pub fn list_owner_repos(owner: &str, token: Option<&str>, mode: Fetch, skip: &[&str]) -> Result<Vec<String>> {
    let json = match get(&format!("{API}/orgs/{owner}/repos?per_page=100"), "application/vnd.github+json", token, mode)? {
        Some(j) => j,
        // không phải tổ chức: là tài khoản cá nhân
        None => get(&format!("{API}/users/{owner}/repos?per_page=100&type=owner"), "application/vnd.github+json", token, mode)?
            .ok_or_else(|| anyhow::anyhow!("không thấy tài khoản GitHub {owner}"))?,
    };
    let repos: Vec<ApiRepo> = serde_json::from_str(&json).context("GitHub trả dữ liệu lạ")?;
    Ok(pick_store_repos(repos, owner, skip))
}

fn pick_store_repos(repos: Vec<ApiRepo>, owner: &str, skip: &[&str]) -> Vec<String> {
    repos
        .into_iter()
        .filter(|r| {
            !r.fork
                && !r.archived
                && !r.private
                && !r.name.eq_ignore_ascii_case(owner)
                && r.name != ".github"
                && !r.topics.iter().any(|t| t == HIDE_TOPIC)
                && !skip.iter().any(|s| s.eq_ignore_ascii_case(&r.full_name))
        })
        .map(|r| r.html_url)
        .collect()
}

// ---------- README: Markdown → chữ ----------

/// Đổi Markdown sang chữ để hiển thị: bỏ ảnh, huy hiệu, thẻ HTML, ký hiệu định dạng;
/// link chỉ giữ chữ; gạch đầu dòng thành "•"; bảng thành "a · b".
pub fn markdown_to_text(md: &str) -> String {
    let md = strip_between(md, "<!--", "-->");
    let mut out: Vec<String> = Vec::new();
    let mut in_code = false;
    let mut join_next = false;
    for raw in md.lines() {
        let line = raw.trim_end();
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            out.push(format!("    {line}"));
            continue;
        }
        // dòng kẻ bảng |---|:--:| và đường kẻ ngang
        if !t.is_empty() && t.chars().all(|c| "|-: =*_".contains(c)) && (t.contains('|') || t.len() >= 3) {
            continue;
        }
        // gạch đầu dòng: tách ra trước, vì "*" còn là ký hiệu in nghiêng
        let bullet = ["- ", "* ", "+ "].iter().find_map(|b| t.strip_prefix(b));
        if let Some(rest) = bullet {
            let rest = rest.trim_start_matches("[ ] ").trim_start_matches("[x] ");
            let item = inline_text(rest);
            if !item.is_empty() {
                let indent = (raw.len() - raw.trim_start().len()).min(8);
                out.push(format!("{}• {item}", " ".repeat(indent)));
            }
            continue;
        }
        let mut s = inline_text(t);
        if s.trim().is_empty() {
            if !t.is_empty() {
                continue; // dòng chỉ có ảnh/huy hiệu/thẻ HTML
            }
            out.push(String::new());
            continue;
        }
        if let Some(h) = s.strip_prefix('#') {
            s = h.trim_start_matches('#').trim().to_string();
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
            out.push(s);
            continue;
        }
        // dòng chỉ có dấu ngăn ("·", "|", "•") giữa các link HTML: nối dòng trước và sau thành một
        if !s.chars().any(char::is_alphanumeric) {
            join_next = out.last().is_some_and(|l| !l.trim().is_empty());
            continue;
        }
        if s.starts_with('|') {
            s = s.trim_matches('|').split('|').map(str::trim).collect::<Vec<_>>().join(" · ");
        } else if let Some(rest) = s.strip_prefix("> ") {
            s = rest.to_string();
        }
        match out.last_mut() {
            Some(prev) if join_next => {
                prev.push_str(" · ");
                prev.push_str(&s);
            }
            _ => out.push(s),
        }
        join_next = false;
    }
    // gộp các dòng trống liên tiếp
    let mut text = String::new();
    let mut blank = 0;
    for l in out {
        if l.trim().is_empty() {
            blank += 1;
            if blank > 1 || text.is_empty() {
                continue;
            }
        } else {
            blank = 0;
        }
        text.push_str(&l);
        text.push('\n');
    }
    let text = text.trim().to_string();
    if text.chars().count() > README_MAX_CHARS {
        let cut: String = text.chars().take(README_MAX_CHARS).collect();
        format!("{}…", cut.trim_end())
    } else {
        text
    }
}

/// Đoạn văn đầu tiên của README (bỏ tiêu đề), cắt gọn làm câu tóm tắt.
pub fn readme_summary(readme: &str) -> String {
    let para = readme
        .split("\n\n")
        .map(str::trim)
        .find(|p| {
            !p.is_empty()
                && p.lines().count() >= 1
                && !p.starts_with('•')
                && !p.starts_with("    ")
                && p.split_whitespace().count() >= 4
        })
        .unwrap_or("");
    let one_line = para.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > 180 {
        let cut: String = one_line.chars().take(180).collect();
        format!("{}…", cut.trim_end())
    } else {
        one_line
    }
}

fn strip_between(s: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(open) {
        out.push_str(&rest[..i]);
        match rest[i + open.len()..].find(close) {
            Some(j) => rest = &rest[i + open.len() + j + close.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Bỏ định dạng trong một dòng: ảnh, link, thẻ HTML, **, `, ~~.
fn inline_text(line: &str) -> String {
    let c: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    // tìm vị trí ký tự `close` khớp, tính cả ngoặc lồng nhau
    let find_close = |from: usize, open: char, close: char| -> Option<usize> {
        let mut depth = 0;
        for (k, ch) in c.iter().enumerate().skip(from) {
            if *ch == open {
                depth += 1;
            } else if *ch == close {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
        }
        None
    };
    while i < c.len() {
        match c[i] {
            // ảnh ![..](..) và huy hiệu [![..](..)](..): bỏ hẳn
            '!' if c.get(i + 1) == Some(&'[') => {
                if let Some(e) = find_close(i + 1, '[', ']') {
                    if c.get(e + 1) == Some(&'(') {
                        if let Some(p) = find_close(e + 1, '(', ')') {
                            i = p + 1;
                            continue;
                        }
                    }
                }
                out.push('!');
                i += 1;
            }
            // link [chữ](url) → chữ; [chữ][ref] → chữ
            '[' => {
                if let Some(e) = find_close(i, '[', ']') {
                    let inner: String = c[i + 1..e].iter().collect();
                    let inner = inline_text(&inner);
                    if c.get(e + 1) == Some(&'(') {
                        if let Some(p) = find_close(e + 1, '(', ')') {
                            out.push_str(&inner);
                            i = p + 1;
                            continue;
                        }
                    }
                    if c.get(e + 1) == Some(&'[') {
                        if let Some(p) = find_close(e + 1, '[', ']') {
                            out.push_str(&inner);
                            i = p + 1;
                            continue;
                        }
                    }
                    // định nghĩa link "[ref]: url" thì bỏ cả dòng
                    if c.get(e + 1) == Some(&':') && i == 0 {
                        return String::new();
                    }
                }
                out.push('[');
                i += 1;
            }
            '<' => {
                if let Some(e) = c[i..].iter().position(|&x| x == '>') {
                    let tag: String = c[i + 1..i + e].iter().collect();
                    // <https://…>: link tự động, giữ địa chỉ
                    if tag.starts_with("http") {
                        out.push_str(&tag);
                        i += e + 1;
                        continue;
                    }
                    // thẻ HTML (<p …>, </div>, <br/>): bỏ thẻ, giữ chữ bên trong
                    if tag.trim_start_matches('/').chars().next().is_some_and(|x| x.is_ascii_alphabetic()) {
                        i += e + 1;
                        continue;
                    }
                }
                out.push('<');
                i += 1;
            }
            '*' | '`' => i += 1,
            '_' if c.get(i + 1) == Some(&'_') => i += 2,
            '~' if c.get(i + 1) == Some(&'~') => i += 2,
            '&' => {
                let rest: String = c[i..c.len().min(i + 8)].iter().collect();
                let (rep, n) = if rest.starts_with("&nbsp;") {
                    (" ", 6)
                } else if rest.starts_with("&amp;") {
                    ("&", 5)
                } else if rest.starts_with("&lt;") {
                    ("<", 4)
                } else if rest.starts_with("&gt;") {
                    (">", 4)
                } else if rest.starts_with("&quot;") {
                    ("\"", 6)
                } else {
                    ("&", 1)
                };
                out.push_str(rep);
                i += n;
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_repo_links() {
        let want = Some(("PenTaEcosystem".to_string(), "PentaPen".to_string()));
        for s in [
            "https://github.com/PenTaEcosystem/PentaPen",
            "https://github.com/PenTaEcosystem/PentaPen/",
            "github.com/PenTaEcosystem/PentaPen.git",
            "git@github.com:PenTaEcosystem/PentaPen.git",
            "https://github.com/PenTaEcosystem/PentaPen/tree/main/src",
            "  PenTaEcosystem/PentaPen ",
        ] {
            assert_eq!(parse_repo(s), want, "{s}");
        }
        assert_eq!(parse_repo("ghi chú"), None);
        assert_eq!(parse_repo("https://huggingface.co/Qwen/Qwen2.5-7B-Instruct"), None);
        assert_eq!(repo_key("https://huggingface.co/Qwen/Qwen2.5-7B-Instruct"), None);
        assert_eq!(repo_key("https://github.com/A/B"), Some("a/b".into()));
    }

    #[test]
    fn markdown_becomes_plain_text() {
        let md = "<!-- ẩn -->\n<p align=\"center\"><img src=\"logo.png\"></p>\n\n# PentaPen\n\n[![CI](https://x/badge.svg)](https://x) ![x](y.png)\n\nGhi chú **tay** vô hạn, xem [hướng dẫn](https://docs) và `code`.\n\n## Cài\n\n- Bước một\n- Bước *hai*\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n```sh\ncargo run\n```\n";
        let t = markdown_to_text(md);
        assert_eq!(
            t,
            "PentaPen\n\nGhi chú tay vô hạn, xem hướng dẫn và code.\n\nCài\n\n• Bước một\n• Bước hai\n\nA · B\n1 · 2\n\n    cargo run"
        );
        assert_eq!(readme_summary(&t), "Ghi chú tay vô hạn, xem hướng dẫn và code.");
        // menu link HTML viết mỗi link một dòng, ngăn bằng "·"
        let nav = "<p>\n<a href=\"a\">Trang chủ</a>\n·\n<a href=\"b\">Tài liệu</a>\n·\n<a href=\"c\">Diễn đàn</a>\n</p>\n\nNội dung";
        assert_eq!(markdown_to_text(nav), "Trang chủ · Tài liệu · Diễn đàn\n\nNội dung");
    }

    /// Gọi GitHub thật: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn fetches_real_repo() {
        let info = fetch_repo("PenTaEcosystem", "PentaStore", token().as_deref(), Fetch::Revalidate).unwrap();
        // lần hai: hỏi lại kèm ETag, dữ liệu phải y hệt
        let again = fetch_repo("PenTaEcosystem", "PentaStore", token().as_deref(), Fetch::Revalidate).unwrap();
        assert_eq!(info, again);
        assert_eq!(fetch_repo("PenTaEcosystem", "PentaStore", None, Fetch::CacheOnly).unwrap(), info);
        let found = list_owner_repos("PenTaEcosystem", token().as_deref(), Fetch::Revalidate, &["PenTaEcosystem/PentaStore"]).unwrap();
        eprintln!("repo tự tìm: {found:?}");
        assert!(!found.iter().any(|u| u.ends_with("/PentaStore") || u.ends_with("/PenTaEcosystem")));
        assert_eq!(info.full_name, "PenTaEcosystem/PentaStore");
        assert!(!info.readme.is_empty());
        eprintln!("{} · {} sao · {}\n---\n{}", info.full_name, info.stars, info.summary(), &info.readme.chars().take(600).collect::<String>());
    }

    #[test]
    fn picks_only_real_app_repos() {
        let json = r#"[
          {"full_name":"P/App","name":"App","owner":{"login":"P"},"html_url":"https://github.com/P/App"},
          {"full_name":"P/Fork","name":"Fork","owner":{"login":"P"},"html_url":"https://github.com/P/Fork","fork":true},
          {"full_name":"P/Old","name":"Old","owner":{"login":"P"},"html_url":"https://github.com/P/Old","archived":true},
          {"full_name":"P/P","name":"P","owner":{"login":"P"},"html_url":"https://github.com/P/P"},
          {"full_name":"P/Hidden","name":"Hidden","owner":{"login":"P"},"html_url":"https://github.com/P/Hidden","topics":["penta-store-hide"]},
          {"full_name":"P/Store","name":"Store","owner":{"login":"P"},"html_url":"https://github.com/P/Store"}
        ]"#;
        let repos: Vec<ApiRepo> = serde_json::from_str(json).unwrap();
        assert_eq!(pick_store_repos(repos, "P", &["p/store"]), vec!["https://github.com/P/App".to_string()]);
    }

    #[test]
    fn parses_release() {
        let r = parse_release(r###"{"tag_name":"v0.3.0","name":"","published_at":"2026-12-01T08:00:00Z","body":"## Mới\n- Thêm **xuất PDF**","html_url":"https://x"}"###).unwrap();
        assert_eq!((r.tag.as_str(), r.name.as_str(), r.date.as_str()), ("v0.3.0", "v0.3.0", "2026-12-01"));
        assert_eq!(r.notes, "Mới\n• Thêm xuất PDF");
    }

    #[test]
    fn summary_prefers_description() {
        let r = RepoInfo { description: "Mô tả repo".into(), readme: "Đoạn đầu của README dài hơn một chút.".into(), ..Default::default() };
        assert_eq!(r.summary(), "Mô tả repo");
        let r = RepoInfo { readme: "Tiêu đề\n\nĐoạn đầu của README dài hơn một chút.".into(), ..Default::default() };
        assert_eq!(r.summary(), "Đoạn đầu của README dài hơn một chút.");
    }
}
