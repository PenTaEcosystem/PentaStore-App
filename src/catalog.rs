//! Danh mục app (catalog/*.json) và tìm kiếm không dấu.
use serde::Deserialize;

/// Hai kho: mỗi kho là một ứng dụng riêng trong menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Penta,
    Frappe,
}

impl Kind {
    /// Tên file .desktop, cũng là app id trên Wayland.
    pub fn app_id(self) -> &'static str {
        match self {
            Kind::Penta => "penta-store",
            Kind::Frappe => "frappe-store",
        }
    }

    pub fn other(self) -> Kind {
        match self {
            Kind::Penta => Kind::Frappe,
            Kind::Frappe => Kind::Penta,
        }
    }

    pub fn catalog(self) -> Catalog {
        let json = match self {
            Kind::Penta => include_str!("../catalog/penta.json"),
            Kind::Frappe => include_str!("../catalog/frappe.json"),
        };
        serde_json::from_str(json).expect("danh mục hỏng")
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Catalog {
    pub name: String,
    pub tagline: String,
    /// `users/<tên>` hoặc `orgs/<tên>` trên API GitHub
    pub github: String,
    pub featured: Vec<String>,
    pub categories: Vec<Category>,
    /// Repo không phải app, không hiện khi tự tìm repo mới
    #[serde(default)]
    pub ignore: Vec<String>,
    pub apps: Vec<App>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Category {
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct App {
    pub id: String,
    pub name: String,
    pub category: String,
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub features: Vec<String>,
    pub license: String,
    #[serde(default)]
    pub developer: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub site: String,
    /// App khác phải có trước (vd. ERPNext)
    #[serde(default)]
    pub requires: String,
    #[serde(default)]
    pub experimental: bool,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Action {
    /// App có file .desktop trên máy
    Desktop { id: String },
    /// Thành phần của bộ Penta Business, cài bằng `penta-suite`
    Suite { parts: Vec<String>, url: String },
    /// App chạy trên máy chủ Frappe dùng chung, cài bằng `penta-frappe add <app>`
    Frappe { app: String, url: String },
    /// Chưa cài tự động được: mở trang GitHub
    Link,
}

impl App {
    /// `owner/repo` viết thường.
    pub fn repo_key(&self) -> Option<String> {
        self.repo.strip_prefix("https://github.com/").map(|r| r.trim_end_matches('/').to_lowercase())
    }
}

impl Catalog {
    pub fn get(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|a| a.id == id)
    }

    pub fn label(&self, key: &str) -> &str {
        self.categories.iter().find(|c| c.key == key).map(|c| c.label.as_str()).unwrap_or("")
    }

    /// Mọi từ phải khớp; khớp ở tên đứng trước, rồi tới mô tả ngắn, rồi phần còn lại.
    pub fn search(&self, query: &str) -> Vec<&App> {
        let q = fold(query);
        let words: Vec<&str> = q.split_whitespace().collect();
        let mut hits: Vec<(u32, &App)> = self
            .apps
            .iter()
            .filter_map(|a| {
                let fields = [
                    (fold(&a.name), 8),
                    (fold(&format!("{} {}", a.summary, self.label(&a.category))), 3),
                    (fold(&format!("{} {} {}", a.description, a.features.join(" "), a.repo)), 1),
                ];
                let mut total = 0;
                for w in &words {
                    total += fields.iter().filter(|(t, _)| t.contains(w)).map(|(_, p)| *p).max()?;
                }
                Some((total, a))
            })
            .collect();
        hits.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        hits.into_iter().map(|(_, a)| a).collect()
    }
}

/// Chữ thường, bỏ dấu tiếng Việt.
pub fn fold(s: &str) -> String {
    const GROUPS: [(&str, char); 7] = [
        ("àáảãạăằắẳẵặâầấẩẫậ", 'a'),
        ("èéẻẽẹêềếểễệ", 'e'),
        ("ìíỉĩị", 'i'),
        ("òóỏõọôồốổỗộơờớởỡợ", 'o'),
        ("ùúủũụưừứửữự", 'u'),
        ("ỳýỷỹỵ", 'y'),
        ("đ", 'd'),
    ];
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| GROUPS.iter().find(|(g, _)| g.contains(c)).map_or(c, |(_, b)| *b))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn danh_muc_hop_le_va_du_icon() {
        for kind in [Kind::Penta, Kind::Frappe] {
            let c = kind.catalog();
            for a in &c.apps {
                assert!(!c.label(&a.category).is_empty(), "{}: nhóm lạ", a.id);
                assert!(crate::asset(&format!("icons/{}.png", a.id)).is_some(), "{}: thiếu icon", a.id);
                assert!(a.action != Action::Link || !a.repo.is_empty(), "{}: thiếu repo", a.id);
                assert_eq!(c.apps.iter().filter(|b| b.id == a.id).count(), 1, "{}: trùng id", a.id);
            }
            assert!(c.featured.iter().all(|id| c.get(id).is_some()));
        }
    }

    #[test]
    fn moi_app_frappe_deu_co_anh() {
        for a in &Kind::Frappe.catalog().apps {
            assert!(crate::asset(&format!("shots/{}-1.jpg", a.id)).is_some(), "{}: thiếu ảnh", a.id);
            assert!(crate::asset(&format!("shots/{}-thumb.jpg", a.id)).is_some(), "{}: thiếu ảnh bìa", a.id);
        }
    }

    #[test]
    fn tim_khong_dau() {
        let c = Kind::Frappe.catalog();
        assert_eq!(c.search("crm")[0].id, "crm");
        assert!(c.search("nhan su").iter().any(|a| a.id == "hrms"));
        assert!(c.search("khong co app nay").is_empty());
    }
}
