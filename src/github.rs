//! Số sao, ngày cập nhật và repo mới từ GitHub. Một lượt gọi cho mỗi trang 100 repo, nhớ lại 6 giờ.
use crate::catalog::{Catalog, Kind};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

const MAX_AGE: Duration = Duration::from_secs(6 * 3600);
/// Gắn topic này cho repo nào không muốn hiện trong Store.
const HIDE_TOPIC: &str = "penta-store-hide";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Repo {
    pub name: String,
    pub full_name: String,
    pub html_url: String,
    pub description: Option<String>,
    pub stargazers_count: u64,
    pub pushed_at: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub fork: bool,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub topics: Vec<String>,
}

fn cache_file(kind: Kind) -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"));
    base.join("penta-store").join(format!("{}-repos.json", kind.app_id()))
}

/// Bản đã nhớ, kèm cờ còn mới hay không.
pub fn cached(kind: Kind) -> Option<(Vec<Repo>, bool)> {
    let path = cache_file(kind);
    let repos = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let fresh = path.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a < MAX_AGE);
    Some((repos, fresh))
}

pub fn fetch(kind: Kind, catalog: &Catalog) -> Result<Vec<Repo>> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build();
    let mut all: Vec<Repo> = vec![];
    for page in 1..=4 {
        let url = format!("https://api.github.com/{}/repos?per_page=100&sort=pushed&page={page}", catalog.github);
        let text = agent.get(&url).set("User-Agent", "penta-store").call()?.into_string()?;
        let batch: Vec<Repo> = serde_json::from_str(&text)?;
        let last = batch.len() < 100;
        all.extend(batch);
        if last {
            break;
        }
    }
    let path = cache_file(kind);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_vec(&all)?)?;
    Ok(all)
}

/// Repo của hệ sinh thái chưa có trong danh mục (bỏ fork, repo đã ngừng và repo bị ẩn).
pub fn new_repos<'a>(catalog: &Catalog, repos: &'a [Repo]) -> Vec<&'a Repo> {
    repos
        .iter()
        .filter(|r| !r.fork && !r.archived && !r.private && !r.topics.iter().any(|t| t == HIDE_TOPIC))
        .filter(|r| !catalog.ignore.iter().any(|i| i.eq_ignore_ascii_case(&r.name)))
        .filter(|r| !catalog.apps.iter().any(|a| a.repo_key().as_deref() == Some(&r.full_name.to_lowercase())))
        .collect()
}

/// 42200 → "42,2k"
pub fn stars(n: u64) -> String {
    if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0).replace('.', ",")
    } else {
        n.to_string()
    }
}

/// "2026-12-16T10:35:21Z" → "16/12/2026"
pub fn day(iso: &str) -> String {
    match (iso.get(0..4), iso.get(5..7), iso.get(8..10)) {
        (Some(y), Some(m), Some(d)) => format!("{d}/{m}/{y}"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str) -> Repo {
        Repo {
            name: name.into(),
            full_name: format!("PenTaEcosystem/{name}"),
            html_url: String::new(),
            description: None,
            stargazers_count: 0,
            pushed_at: None,
            archived: false,
            fork: false,
            private: false,
            topics: vec![],
        }
    }

    #[test]
    fn chi_hien_repo_moi() {
        let c = Kind::Penta.catalog();
        let hidden = Repo { topics: vec![HIDE_TOPIC.into()], ..repo("An") };
        let fork = Repo { fork: true, ..repo("Fork") };
        let repos = [repo("PentaPen"), repo("PentaStore-App"), repo("AppMoi"), hidden, fork];
        let names: Vec<_> = new_repos(&c, &repos).iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["AppMoi"]);
    }

    #[test]
    fn dinh_dang() {
        assert_eq!(stars(42200), "42,2k");
        assert_eq!(stars(537), "537");
        assert_eq!(day("2026-12-16T10:35:21Z"), "16/12/2026");
        assert_eq!(day(""), "");
    }
}
