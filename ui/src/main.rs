//! Penta Store: giao diện Slint, gọi `penta-store-core` để đọc danh mục và cài app.
//!
//! Chạy thử:   cargo run --release
//! Danh mục thật: PENTA_STORE_INDEX=<url index.json> PENTA_STORE_PUBKEY=<khóa ed25519 dạng hex>
//! Cài thật (chỉ trên Linux): thêm PENTA_STORE_REAL=1. Không có biến này thì cài chỉ là mô phỏng.
//! GitHub: app có repo GitHub được tự điền tên, mô tả, README, số sao. Dán link repo vào ô tìm
//! kiếm để xem và thêm app chưa có trong danh mục. Có GITHUB_TOKEN hoặc `gh auth login` thì đọc
//! được cả repo riêng; tắt hẳn việc gọi GitHub bằng PENTA_STORE_OFFLINE=1.
//! Tự cập nhật: Store tự tìm repo mới của các tài khoản trong PENTA_STORE_OWNERS (mặc định
//! PenTaEcosystem) và làm mới mỗi PENTA_STORE_REFRESH_MIN phút (mặc định 30, không đăng nhập
//! GitHub thì 180). Repo gắn topic `penta-store-hide` thì không hiện.
//! Giao diện: theme sáng đen trắng là mặc định, PENTA_THEME=dark để dùng theme tối.

use penta_store_core::{self as core, github, App, AppType, Catalog, Fetch, Needs, State};
use slint::{ModelRc, SharedString, VecModel, Weak};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

slint::include_modules!();

const DEMO_INDEX: &str = include_str!("../../data/demo-index.json");

const I_HOME: &str = "M3 11l9-7 9 7v9a1 1 0 01-1 1h-5v-6H9v6H4a1 1 0 01-1-1z";
const I_GRID: &str = "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z";
const I_BUILDING: &str = "M4 21V5l8-3v19M12 9l8 3v9M2 21h20";
const I_BOT: &str = "M5 8h14v11H5zM12 4v4M2 12v4M22 12v4";
const I_CHIP: &str = "M7 7h10v10H7zM10 10h4v4h-4zM9 3v4M15 3v4M9 17v4M15 17v4M3 9h4M3 15h4M17 9h4M17 15h4";
const I_LAYERS: &str = "M12 3l9 5-9 5-9-5zM3 13l9 5 9-5";
const I_CHECK: &str = "M4 12l5 5L20 6";
const I_REFRESH: &str = "M20 11a8 8 0 10-2.3 5.7M20 4v7h-7";
const I_GITHUB: &str = "M9 19c-5 1.5-5-2.5-7-3m14 6v-3.87a3.37 3.37 0 00-.94-2.61c3.14-.35 6.44-1.54 6.44-7A5.44 5.44 0 0020 4.77 5.07 5.07 0 0019.91 1S18.73.65 16 2.48a13.38 13.38 0 00-7 0C6.27.65 5.09 1 5.09 1A5.07 5.07 0 005 4.77a5.44 5.44 0 00-1.5 3.78c0 5.42 3.3 6.61 6.44 7A3.37 3.37 0 009 18.13V22";

const CATS: [(&str, AppType, &str, &str); 5] = [
    ("app", AppType::App, "App", I_GRID),
    ("suite", AppType::Suite, "Bộ doanh nghiệp", I_BUILDING),
    ("agent", AppType::Agent, "Agent", I_BOT),
    ("model", AppType::Model, "Mô hình AI", I_CHIP),
    ("system", AppType::System, "Hệ thống", I_LAYERS),
];

enum Pending {
    Confirm { id: String, via_ai: bool },
    Login { needs: Needs },
}

struct Store {
    catalog: Catalog,
    state: State,
    demo: bool,
    real_install: bool,
    busy: HashMap<String, f32>,
    view: String,
    nav_key: String,
    detail: Option<String>,
    query: String,
    github: bool,
    hf: bool,
    parts: Vec<(&'static str, &'static str, bool)>,
    pending: Option<Pending>,
    toast: String,
    toast_seq: u64,
    /// App từ link GitHub vừa dán vào ô tìm kiếm, chưa thêm vào Store
    preview: Option<App>,
    /// Trạng thái khi tra link GitHub: "Đang lấy…" hoặc lỗi
    gh_status: String,
    offline: bool,
    /// đang hỏi GitHub
    syncing: bool,
    /// lần đồng bộ xong gần nhất (giây Unix)
    last_sync: Option<u64>,
    sync_error: String,
    /// đánh thức luồng đồng bộ khi bấm "Làm mới"
    wake: Option<std::sync::mpsc::Sender<()>>,
}

impl Store {
    /// App trong danh mục, hoặc app GitHub đang xem thử.
    fn find(&self, id: &str) -> Option<&App> {
        self.catalog.get(id).or(self.preview.as_ref().filter(|p| p.id == id))
    }

    fn linked(&self) -> Vec<&App> {
        self.catalog.apps.iter().filter(|a| a.linked).collect()
    }

    fn save_linked(&self) {
        let urls: Vec<&str> = self.catalog.apps.iter().filter(|a| a.linked && !a.auto).map(|a| a.repo.as_str()).collect();
        let p = linked_path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, serde_json::to_vec_pretty(&urls).unwrap_or_default());
    }

    fn needs_ok(&self, a: &App) -> bool {
        match a.needs {
            Needs::None => true,
            Needs::Github => self.github,
            Needs::Huggingface => self.hf,
        }
    }

    fn item(&self, a: &App) -> AppItem {
        let inst = self.state.installed.get(&a.id);
        let busy = self.busy.get(&a.id).copied();
        AppItem {
            id: a.id.as_str().into(),
            name: a.name.as_str().into(),
            category: a.category.as_str().into(),
            developer: a.developer.as_str().into(),
            summary: a.summary.as_str().into(),
            description: a.description.as_str().into(),
            kind: a.kind.label().into(),
            license: a.license.as_str().into(),
            version: if a.version == "latest" { "mới nhất".into() } else { a.version.as_str().into() },
            repo: a.repo.trim_start_matches("https://").into(),
            perms: if a.permissions.is_empty() { "không".into() } else { a.permissions.join(", ").into() },
            need_label: match a.needs {
                Needs::None => "".into(),
                Needs::Github => "Cần GitHub".into(),
                Needs::Huggingface => "Cần Hugging Face".into(),
            },
            icon: if a.icon.is_empty() { I_GITHUB.into() } else { a.icon.as_str().into() },
            readme: a.readme.as_str().into(),
            readme_short: readme_short(&a.readme).into(),
            stars: a.stars.map(|n| if n >= 1000 { format!("{:.1}k", n as f32 / 1000.0) } else { n.to_string() }).unwrap_or_default().into(),
            topics: a.topics.join(" · ").into(),
            github: a.github_key().is_some(),
            linked: a.linked,
            auto: a.auto,
            release_tag: a.release.as_ref().map(|r| r.tag.as_str()).unwrap_or("").into(),
            release_date: a.release.as_ref().map(|r| vn_date(&r.date)).unwrap_or_default().into(),
            release_notes: a.release.as_ref().map(|r| r.notes.as_str()).unwrap_or("").into(),
            pushed: vn_date(&a.pushed).into(),
            action: if !a.linked {
                "".into()
            } else if self.catalog.get(&a.id).is_some() {
                "Mở GitHub".into()
            } else {
                "Thêm vào Store".into()
            },
            official: a.official,
            experimental: a.experimental,
            installed: inst.is_some(),
            installed_version: inst.map(|v| v.as_str()).unwrap_or("").into(),
            has_update: self.state.has_update(a),
            busy: busy.is_some(),
            progress: busy.unwrap_or(0.0),
        }
    }

    fn items<'a>(&self, apps: impl IntoIterator<Item = &'a App>) -> ModelRc<AppItem> {
        ModelRc::new(VecModel::from(apps.into_iter().map(|a| self.item(a)).collect::<Vec<_>>()))
    }

    fn by_ids(&self, ids: &[&str]) -> Vec<&App> {
        ids.iter().filter_map(|id| self.catalog.get(id)).collect()
    }

    fn updates(&self) -> Vec<&App> {
        self.catalog.apps.iter().filter(|a| self.state.has_update(a) && !self.busy.contains_key(&a.id)).collect()
    }
}

/// Phần đầu README (khoảng 1.200 ký tự, cắt ở cuối đoạn) để trang chi tiết không quá dài.
fn readme_short(readme: &str) -> String {
    const LIMIT: usize = 1200;
    if readme.chars().count() <= LIMIT {
        return readme.to_string();
    }
    let head: String = readme.chars().take(LIMIT).collect();
    let cut = head.rfind("\n\n").filter(|&i| i > LIMIT / 3).unwrap_or(head.len());
    format!("{}\n…", head[..cut].trim_end())
}

/// "2026-12-01" → "01/12/2026"
fn vn_date(iso: &str) -> String {
    match (iso.get(0..4), iso.get(5..7), iso.get(8..10)) {
        (Some(y), Some(m), Some(d)) => format!("{d}/{m}/{y}"),
        _ => String::new(),
    }
}

/// Dòng ngày trên trang Khám phá, theo giờ máy: "THỨ BA, 8 THÁNG 12".
fn today_text() -> String {
    use chrono::Datelike;
    let d = chrono::Local::now().date_naive();
    let thu = ["THỨ HAI", "THỨ BA", "THỨ TƯ", "THỨ NĂM", "THỨ SÁU", "THỨ BẢY", "CHỦ NHẬT"][d.weekday().num_days_from_monday() as usize];
    format!("{thu}, {} THÁNG {}", d.day(), d.month())
}

fn nav(key: &str, label: &str, icon: &str, count: usize) -> NavItem {
    NavItem { key: key.into(), label: label.into(), icon: icon.into(), count: count as i32 }
}

fn render(ui: &AppWindow, s: &Store) {
    let upd = s.updates().len();
    let mut navs = vec![nav("home", "Khám phá", I_HOME, 0)];
    navs.extend(CATS.iter().map(|(k, _, l, i)| nav(k, l, i, 0)));
    navs.push(nav("installed", "Đã cài", I_CHECK, s.state.installed.len()));
    navs.push(nav("updates", "Cập nhật", I_REFRESH, upd));
    navs.push(nav("linked", "Từ GitHub", I_GITHUB, s.linked().len()));
    ui.set_nav(ModelRc::new(VecModel::from(navs)));
    ui.set_tabs(ModelRc::new(VecModel::from(vec![
        nav("home", "Khám phá", I_HOME, 0),
        nav("app", "App", I_GRID, 0),
        nav("suite", "Bộ", I_BUILDING, 0),
        nav("model", "AI", I_CHIP, 0),
        nav("updates", "Cập nhật", I_REFRESH, upd),
    ])));

    let story = |id: &str, kicker: &str, title: &str, text: &str, light: bool| {
        s.catalog.get(id).map(|a| Story { kicker: kicker.into(), title: title.into(), text: text.into(), light, app: s.item(a) })
    };
    let stories: Vec<Story> = [
        story("business", "BỘ MỚI", "Cả công ty trên một máy", "ERP, chat khách hàng và bot AI cài một lần. Chọn đúng phần công ty cần.", true),
        story("pentapen", "GẶP GỠ NHÀ PHÁT TRIỂN", "Ghi chú tay không giới hạn", "PentaPen biến màn hình thành trang giấy vô hạn, vẽ hình học ngay trên dữ liệu.", false),
        story("qwen", "AI TRÊN MÁY", "Chạy mô hình ngay trên máy", "Tải mô hình từ Hugging Face, dữ liệu không rời khỏi máy của bạn.", false),
    ]
    .into_iter()
    .flatten()
    .collect();
    ui.set_stories(ModelRc::new(VecModel::from(stories)));

    let official: Vec<&App> = s.catalog.apps.iter().filter(|a| a.official).collect();
    let shelf = |title: &str, target: &str, apps: Vec<&App>| Shelf { title: title.into(), target: target.into(), apps: s.items(apps) };
    ui.set_shelves(ModelRc::new(VecModel::from(vec![
        shelf("App của PentaOS", "app", official),
        shelf("Agent và khung AI", "agent", s.catalog.apps.iter().filter(|a| a.kind == AppType::Agent).collect()),
        shelf("Mô hình AI", "model", s.catalog.apps.iter().filter(|a| a.kind == AppType::Model).collect()),
        shelf("Cho doanh nghiệp và trường học", "suite", s.by_ids(&["business", "learn", "postiz", "anythingllm"])),
    ])));
    ui.set_categories(ModelRc::new(VecModel::from(
        CATS.iter()
            .map(|(k, t, l, i)| nav(k, l, i, s.catalog.apps.iter().filter(|a| a.kind == *t).count()))
            .collect::<Vec<_>>(),
    )));

    let (title, rows): (String, Vec<&App>) = if !s.query.trim().is_empty() {
        let mut found = s.catalog.search(&s.query);
        if found.is_empty() {
            found.extend(s.preview.iter());
        }
        (format!("Kết quả cho “{}”", s.query.trim()), found)
    } else if s.nav_key == "linked" {
        ("Từ GitHub".into(), s.linked())
    } else if let Some((_, t, l, _)) = CATS.iter().find(|(k, ..)| *k == s.nav_key) {
        (l.to_string(), s.catalog.apps.iter().filter(|a| a.kind == *t).collect())
    } else if s.nav_key == "installed" {
        ("Đã cài".into(), s.catalog.apps.iter().filter(|a| s.state.installed.contains_key(&a.id) || s.busy.contains_key(&a.id)).collect())
    } else if s.nav_key == "updates" {
        ("Cập nhật".into(), s.catalog.apps.iter().filter(|a| s.state.has_update(a) || (s.busy.contains_key(&a.id) && s.state.installed.contains_key(&a.id))).collect())
    } else {
        (String::new(), vec![])
    };
    ui.set_list_title(title.into());
    ui.set_empty_text(
        match s.nav_key.as_str() {
            "updates" => "Mọi app đã là bản mới nhất.",
            "installed" => "Chưa cài app nào.",
            "linked" if s.query.trim().is_empty() => "Chưa có app nào. Dán link repo GitHub (vd. github.com/chu-repo/ten-repo) vào ô tìm kiếm để thêm.",
            _ if !s.gh_status.is_empty() => s.gh_status.as_str(),
            _ => "Không có app khớp với từ khóa. Có link GitHub thì dán thẳng vào ô tìm kiếm.",
        }
        .into(),
    );
    ui.set_rows(s.items(rows));
    ui.set_update_count(upd as i32);

    if let Some(a) = s.detail.as_deref().and_then(|id| s.find(id)) {
        ui.set_detail(s.item(a));
        let parts = if a.id == "business" {
            s.parts
                .iter()
                .map(|(n, note, on)| Part { name: (*n).into(), note: (*note).into(), on: *on, locked: *n == "Chatwoot" && s.parts[2].2 })
                .collect()
        } else {
            vec![]
        };
        ui.set_parts(ModelRc::new(VecModel::from(parts)));
        ui.set_similar(s.items(s.catalog.apps.iter().filter(|b| b.id != a.id && (b.kind == a.kind || b.official == a.official)).take(6)));
    }

    let view = if !s.query.trim().is_empty() { "list" } else { s.view.as_str() };
    ui.set_view(view.into());
    ui.set_nav_key(s.nav_key.as_str().into());
    ui.set_logged_in(s.github);
    ui.set_toast(s.toast.as_str().into());
    ui.set_sync_text(sync_text(s).into());
    ui.set_today(today_text().into());
    ui.set_syncing(s.syncing);

    match &s.pending {
        None => ui.set_dlg_open(false),
        Some(Pending::Confirm { id, via_ai }) => {
            let Some(a) = s.catalog.get(id) else { return };
            ui.set_dlg_open(true);
            ui.set_dlg_confirm(true);
            ui.set_dlg_title(if *via_ai { format!("PentaAI sắp cài {}", a.name) } else { format!("Cài {}?", a.name) }.into());
            let perms = if a.permissions.is_empty() { "không".to_string() } else { a.permissions.join(", ") };
            ui.set_dlg_body(
                if *via_ai { "Kể cả ở chế độ Toàn quyền, cài app luôn cần anh xác nhận.".to_string() } else { format!("{} · Quyền: {perms}", a.kind.label()) }.into(),
            );
            ui.set_dlg_source(a.repo.trim_start_matches("https://").into());
            ui.set_dlg_ok("Cài đặt".into());
        }
        Some(Pending::Login { needs }) => {
            let gh = *needs == Needs::Github;
            ui.set_dlg_open(true);
            ui.set_dlg_confirm(false);
            ui.set_dlg_title(if gh { "Cần đăng nhập GitHub" } else { "Cần đăng nhập Hugging Face" }.into());
            ui.set_dlg_body(
                if gh {
                    "App này nằm trong repo riêng. Đăng nhập một lần bằng gh auth login trong Cài đặt → Tài khoản rồi quay lại cài tiếp."
                } else {
                    "Mô hình này cần đồng ý điều khoản trên Hugging Face. Đăng nhập một lần bằng hf auth login trong Cài đặt → Tài khoản."
                }
                .into(),
            );
            ui.set_dlg_ok("Mở Cài đặt → Tài khoản".into());
        }
    }
}

type Shared = Arc<Mutex<Store>>;

fn refresh(weak: &Weak<AppWindow>, store: &Shared) {
    let weak = weak.clone();
    let store = store.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            render(&ui, &store.lock().unwrap());
        }
    });
}

fn say(weak: &Weak<AppWindow>, store: &Shared, text: String) {
    let seq = {
        let mut s = store.lock().unwrap();
        s.toast = text;
        s.toast_seq += 1;
        s.toast_seq
    };
    refresh(weak, store);
    let (weak, store) = (weak.clone(), store.clone());
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(3500));
        let mut s = store.lock().unwrap();
        if s.toast_seq == seq {
            s.toast.clear();
            drop(s);
            refresh(&weak, &store);
        }
    });
}

// ---------- GitHub ----------

fn linked_path() -> std::path::PathBuf {
    State::path().with_file_name("linked.json")
}

/// Chính repo của Store: không tự liệt kê như một app.
const STORE_REPOS: [&str; 2] = ["PenTaEcosystem/PentaStore", "PenTaEcosystem/PentaStore-App"];

/// Các tài khoản GitHub mà Store tự tìm app mới. Đổi bằng PENTA_STORE_OWNERS="A,B".
fn owners() -> Vec<String> {
    std::env::var("PENTA_STORE_OWNERS")
        .ok()
        .map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_else(|| vec!["PenTaEcosystem".into()])
}

fn saved_links() -> Vec<String> {
    std::fs::read(linked_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq)]
enum Origin {
    Catalog,
    Saved,
    Auto,
}

/// Một lượt đồng bộ với GitHub:
/// 1. tải lại danh mục có chữ ký (nếu Store dùng danh mục thật),
/// 2. tìm repo mới trong các tài khoản PentaOS,
/// 3. làm mới tên, mô tả, số sao, README, bản phát hành của mọi app có repo GitHub.
///
/// `Fetch::CacheOnly` chỉ đọc bộ đệm (hiện ngay lúc mở), `Revalidate` hỏi lại GitHub.
fn sync_github(weak: &Weak<AppWindow>, store: &Shared, token: Option<&str>, mode: Fetch) -> Vec<String> {
    let mut errors = Vec::new();
    if mode == Fetch::Revalidate {
        if let Some((url, key)) = catalog_source() {
            match core::fetch_catalog(&url, &key) {
                Ok(c) => {
                    let mut s = store.lock().unwrap();
                    let extra: Vec<App> = s.catalog.apps.drain(..).filter(|a| a.linked).collect();
                    s.catalog = c;
                    s.catalog.apps.extend(extra);
                }
                Err(e) => errors.push(format!("danh mục {url}: {e:#}")),
            }
        }
    }

    let mut discovered = Vec::new();
    let mut discovery_ok = true;
    for owner in owners() {
        match github::list_owner_repos(&owner, token, mode, &STORE_REPOS) {
            Ok(v) => discovered.extend(v),
            Err(e) => {
                discovery_ok = false;
                errors.push(format!("tài khoản {owner}: {e:#}"));
            }
        }
    }

    // Danh sách repo cần làm mới, mỗi repo một lần: danh mục > anh tự thêm > tự tìm thấy.
    let mut jobs: Vec<(String, Origin)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    {
        let s = store.lock().unwrap();
        let catalog: Vec<String> = s.catalog.apps.iter().filter(|a| !a.linked && a.github_key().is_some()).map(|a| a.repo.clone()).collect();
        for (urls, origin) in [(catalog, Origin::Catalog), (saved_links(), Origin::Saved), (discovered, Origin::Auto)] {
            for url in urls {
                let Some(key) = github::repo_key(&url) else { continue };
                if origin != Origin::Catalog && s.catalog.apps.iter().any(|a| !a.linked && a.github_key().as_deref() == Some(&key)) {
                    continue; // đã có trong danh mục chính thức
                }
                if seen.insert(key) {
                    jobs.push((url, origin));
                }
            }
        }
    }

    // Tải song song; app trong danh mục xong cái nào hiện cái đó.
    let results: Vec<(String, Origin, anyhow::Result<core::RepoInfo>)> = std::thread::scope(|sc| {
        let handles: Vec<_> = jobs
            .into_iter()
            .map(|(url, origin)| {
                let (weak, store) = (weak.clone(), store.clone());
                sc.spawn(move || {
                    let r = github::repo_info(&url, token, mode);
                    if let (Origin::Catalog, Ok(info)) = (origin, &r) {
                        let key = github::repo_key(&url);
                        let mut s = store.lock().unwrap();
                        for a in s.catalog.apps.iter_mut().filter(|a| !a.linked && a.github_key() == key) {
                            a.enrich(info);
                        }
                        drop(s);
                        refresh(&weak, &store);
                    }
                    (url, origin, r)
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });

    // Dựng lại mục "Từ GitHub". App nào lần này lỗi mạng thì giữ bản cũ.
    {
        let mut s = store.lock().unwrap();
        let old: Vec<App> = s.catalog.apps.iter().filter(|a| a.linked).cloned().collect();
        let saved_now: Vec<Option<String>> = saved_links().iter().map(|u| github::repo_key(u)).collect();
        let mut fresh: Vec<App> = Vec::new();
        for (url, origin, r) in &results {
            if *origin == Origin::Catalog {
                if let Err(e) = r {
                    errors.push(format!("{url}: {e:#}"));
                }
                continue;
            }
            match r {
                Ok(info) => {
                    let mut a = App::from_repo(info);
                    a.auto = *origin == Origin::Auto;
                    fresh.push(a);
                }
                Err(e) => errors.push(format!("{url}: {e:#}")),
            }
        }
        for a in old {
            let key = a.github_key();
            if fresh.iter().any(|f| f.github_key() == key) {
                continue;
            }
            let keep = if a.auto { !discovery_ok } else { saved_now.contains(&key) };
            if keep {
                fresh.push(a);
            }
        }
        // anh tự thêm đứng trước, rồi tới app tự tìm thấy
        fresh.sort_by_key(|a| a.auto);
        s.catalog.apps.retain(|a| !a.linked);
        s.catalog.apps.extend(fresh);
        if mode == Fetch::Revalidate {
            s.last_sync = Some(github::now());
            s.sync_error = if errors.is_empty() { String::new() } else { errors.join("\n") };
        }
    }
    refresh(weak, store);
    errors
}

/// Đồng bộ lúc mở Store, rồi định kỳ (30 phút khi có token GitHub, 3 giờ khi không;
/// đổi bằng PENTA_STORE_REFRESH_MIN), hoặc ngay khi bấm "Làm mới".
fn start_github_sync(weak: Weak<AppWindow>, store: Shared, wake: std::sync::mpsc::Receiver<()>) {
    std::thread::spawn(move || {
        let token = github::token();
        // hiện ngay bản đã lưu từ lần trước, chưa cần mạng
        sync_github(&weak, &store, token.as_deref(), Fetch::CacheOnly);
        let minutes: u64 = std::env::var("PENTA_STORE_REFRESH_MIN")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(if token.is_some() { 30 } else { 180 })
            .max(1);
        loop {
            store.lock().unwrap().syncing = true;
            refresh(&weak, &store);
            for e in sync_github(&weak, &store, token.as_deref(), Fetch::Revalidate) {
                eprintln!("GitHub: {e}");
            }
            store.lock().unwrap().syncing = false;
            refresh(&weak, &store);
            match wake.recv_timeout(Duration::from_secs(minutes * 60)) {
                Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    while wake.try_recv().is_ok() {} // gộp các lần bấm liên tiếp
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
}

fn sync_text(s: &Store) -> String {
    if s.offline {
        return "Không kết nối GitHub (chế độ ngoại tuyến)".into();
    }
    if s.syncing {
        return "Đang cập nhật từ GitHub…".into();
    }
    let Some(at) = s.last_sync else { return "Chưa cập nhật từ GitHub".into() };
    let m = github::now().saturating_sub(at) / 60;
    let when = match m {
        0 => "vừa xong".to_string(),
        1..=59 => format!("{m} phút trước"),
        _ => format!("{} giờ trước", m / 60),
    };
    if s.sync_error.is_empty() {
        format!("Cập nhật từ GitHub {when}")
    } else {
        let n = s.sync_error.lines().count();
        let hint = if s.github { "" } else { " (repo riêng cần đăng nhập GitHub)" };
        format!("Cập nhật {when} · {n} repo chưa tải được{hint}")
    }
}

/// Ô tìm kiếm nhận link GitHub chưa có trong Store: đợi người dùng gõ xong
/// (0,6 giây không đổi) rồi mới hỏi GitHub, để không tốn lượt gọi.
fn start_github_lookup(weak: Weak<AppWindow>, store: Shared, query: String) {
    {
        let mut s = store.lock().unwrap();
        s.preview = None;
        s.gh_status.clear();
        let q = query.trim();
        let looks_like_repo = q.contains("github.com/") || (q.matches('/').count() == 1 && !q.contains(' '));
        if s.offline || !looks_like_repo || github::parse_repo(q).is_none() || s.catalog.find_repo(q).is_some() {
            return;
        }
        s.gh_status = "Đang lấy thông tin từ GitHub…".into();
    }
    refresh(&weak, &store);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        if store.lock().unwrap().query != query {
            return; // người dùng còn đang gõ
        }
        let result = github::repo_info(query.trim(), github::token().as_deref(), Fetch::Revalidate);
        {
            let mut s = store.lock().unwrap();
            if s.query != query {
                return;
            }
            match result {
                Ok(info) => {
                    // link dạng khác của một app đã có (vd. repo đã đổi tên)
                    if let Some(a) = s.catalog.find_repo(&info.full_name).cloned() {
                        s.preview = Some(a);
                    } else {
                        s.preview = Some(App::from_repo(&info));
                    }
                    s.gh_status.clear();
                }
                Err(e) => s.gh_status = format!("Không lấy được repo này: {e}"),
            }
        }
        refresh(&weak, &store);
    });
}

fn open_url(url: &str) {
    let url = if url.starts_with("https://") { url.to_string() } else { format!("https://{url}") };
    let url = url.as_str();
    #[cfg(windows)]
    let r = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    if let Err(e) = r {
        eprintln!("không mở được {url}: {e}");
    }
}

fn cache_dir() -> std::path::PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("penta-store")
}

/// Cài hoặc cập nhật trên luồng riêng để giao diện không bị đứng.
fn start_install(weak: Weak<AppWindow>, store: Shared, id: String, update: bool) {
    let (app, real) = {
        let mut s = store.lock().unwrap();
        let Some(app) = s.catalog.get(&id).cloned() else { return };
        if s.busy.contains_key(&id) {
            return;
        }
        s.busy.insert(id.clone(), 0.0);
        (app, s.real_install)
    };
    refresh(&weak, &store);
    std::thread::spawn(move || {
        let progress = |p: f32| {
            store.lock().unwrap().busy.insert(app.id.clone(), p.clamp(0.0, 1.0));
            refresh(&weak, &store);
        };
        let result: anyhow::Result<()> = if real {
            (|| {
                let dl = app.download_for(std::env::consts::ARCH).ok_or_else(|| anyhow::anyhow!("chưa có bản cho máy này"))?;
                let file = cache_dir().join(format!("{}-{}", app.id, app.version));
                core::download(dl, &file, |p| progress(p * 0.9))?;
                core::run(&core::install_command(&dl.format, &file, &app.id)?)
            })()
        } else {
            let mut p = 0.0f32;
            while p < 1.0 {
                std::thread::sleep(Duration::from_millis(180));
                p += 0.08;
                progress(p);
            }
            Ok(())
        };
        let msg = {
            let mut s = store.lock().unwrap();
            s.busy.remove(&app.id);
            match result {
                Ok(()) => {
                    s.state.installed.insert(app.id.clone(), app.version.clone());
                    if !s.demo {
                        let _ = s.state.save();
                    }
                    if update { format!("{} đã lên bản {}.", app.name, app.version) } else { format!("{} đã cài xong.", app.name) }
                }
                Err(e) => format!("Không cài được {}: {e}", app.name),
            }
        };
        say(&weak, &store, msg);
    });
}

/// Danh mục thật (link index.json + khóa ed25519) nếu được cấu hình.
fn catalog_source() -> Option<(String, [u8; 32])> {
    let (url, key_hex) = (std::env::var("PENTA_STORE_INDEX").ok()?, std::env::var("PENTA_STORE_PUBKEY").ok()?);
    let key: Option<[u8; 32]> = (0..32)
        .map(|i| key_hex.get(i * 2..i * 2 + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
        .collect::<Option<Vec<u8>>>()
        .and_then(|v| v.try_into().ok());
    if key.is_none() {
        eprintln!("PENTA_STORE_PUBKEY phải là 64 ký tự hex. Chuyển sang danh mục mẫu.");
    }
    Some((url, key?))
}

fn load_catalog() -> (Catalog, bool) {
    if let Some((url, key)) = catalog_source() {
        match core::fetch_catalog(&url, &key) {
            Ok(c) => return (c, false),
            Err(e) => eprintln!("Không dùng được danh mục {url}: {e:#}. Chuyển sang danh mục mẫu."),
        }
    }
    (Catalog::parse(DEMO_INDEX.as_bytes()).expect("danh mục mẫu hỏng"), true)
}

fn main() -> Result<(), slint::PlatformError> {
    let (catalog, demo) = load_catalog();
    let state = if demo {
        // Danh mục mẫu: trạng thái giả lập trong bộ nhớ, không ghi ra máy.
        let mut s = State::default();
        s.installed.insert("pentakuru".into(), "0.2.5".into());
        s.installed.insert("pentapen".into(), "0.20.1".into());
        s
    } else {
        State::load()
    };
    let store: Shared = Arc::new(Mutex::new(Store {
        catalog,
        state,
        demo,
        real_install: cfg!(target_os = "linux") && std::env::var_os("PENTA_STORE_REAL").is_some() && !demo,
        busy: HashMap::new(),
        view: "home".into(),
        nav_key: "home".into(),
        detail: None,
        query: String::new(),
        github: false,
        hf: false,
        parts: vec![
            ("ERPNext + Frappe HR", "Kế toán, bán hàng, kho, nhân sự", true),
            ("Chatwoot", "Hộp thư chăm sóc khách hàng đa kênh", true),
            ("Bridge AI", "Bot AI trả lời khách, cần Chatwoot", true),
            ("Mattermost", "Chat nội bộ nhân viên", false),
            ("CRM thoại", "Nghe cuộc gọi, nhận diện khách đặt hàng", false),
        ],
        pending: None,
        toast: String::new(),
        toast_seq: 0,
        preview: None,
        gh_status: String::new(),
        offline: std::env::var_os("PENTA_STORE_OFFLINE").is_some(),
        syncing: false,
        last_sync: None,
        sync_error: String::new(),
        wake: None,
    }));

    let ui = AppWindow::new()?;
    // Theme sáng đen trắng là mặc định; PENTA_THEME=dark để dùng theme tối.
    ui.set_dark_theme(std::env::var("PENTA_THEME").is_ok_and(|v| v.eq_ignore_ascii_case("dark")));
    render(&ui, &store.lock().unwrap());
    let weak = ui.as_weak();
    if !store.lock().unwrap().offline {
        let (tx, rx) = std::sync::mpsc::channel();
        store.lock().unwrap().wake = Some(tx);
        start_github_sync(weak.clone(), store.clone(), rx);
    }
    // chữ "cập nhật x phút trước" tự đổi theo thời gian
    let ticker = slint::Timer::default();
    {
        let (store, weak) = (store.clone(), weak.clone());
        ticker.start(slint::TimerMode::Repeated, Duration::from_secs(60), move || refresh(&weak, &store));
    }

    // Gắn một callback chỉ đổi trạng thái rồi vẽ lại.
    let simple = |f: Box<dyn Fn(&mut Store)>| {
        let (store, weak) = (store.clone(), weak.clone());
        move || {
            f(&mut store.lock().unwrap());
            refresh(&weak, &store);
        }
    };

    {
        let (store, weak) = (store.clone(), weak.clone());
        ui.on_go(move |key: SharedString| {
            {
                let mut s = store.lock().unwrap();
                s.query.clear();
                s.nav_key = key.to_string();
                s.view = if key == "home" { "home".into() } else { "list".into() };
                s.detail = None;
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_query("".into());
            }
            refresh(&weak, &store);
        });
    }
    {
        let (store, weak) = (store.clone(), weak.clone());
        ui.on_open(move |id: SharedString| {
            {
                let mut s = store.lock().unwrap();
                s.query.clear();
                s.detail = Some(id.to_string());
                s.view = "detail".into();
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_query("".into());
            }
            refresh(&weak, &store);
        });
    }
    {
        let (store, weak) = (store.clone(), weak.clone());
        ui.on_search(move |q: SharedString| {
            store.lock().unwrap().query = q.to_string();
            start_github_lookup(weak.clone(), store.clone(), q.to_string());
            refresh(&weak, &store);
        });
    }
    ui.on_toggle_login(simple(Box::new(|s| s.github = !s.github)));
    ui.on_open_url(|url: SharedString| open_url(&url));
    {
        let store = store.clone();
        ui.on_refresh_now(move || {
            if let Some(tx) = &store.lock().unwrap().wake {
                let _ = tx.send(());
            }
        });
    }
    {
        let (store, weak) = (store.clone(), weak.clone());
        ui.on_unlink(move |id: SharedString| {
            let name = {
                let mut s = store.lock().unwrap();
                let Some(i) = s.catalog.apps.iter().position(|a| a.id == id.as_str() && a.linked && !a.auto) else { return };
                let a = s.catalog.apps.remove(i);
                s.save_linked();
                s.detail = None;
                s.view = "list".into();
                s.nav_key = "linked".into();
                a.name
            };
            say(&weak, &store, format!("Đã bỏ {} khỏi mục Từ GitHub.", name));
        });
    }
    ui.on_dlg_cancel(simple(Box::new(|s| s.pending = None)));
    {
        let (store, weak) = (store.clone(), weak.clone());
        ui.on_toggle_part(move |i: i32| {
            {
                let mut s = store.lock().unwrap();
                let i = i as usize;
                if i < s.parts.len() {
                    s.parts[i].2 = !s.parts[i].2;
                    if s.parts[2].2 {
                        s.parts[1].2 = true; // Bridge AI cần Chatwoot
                    }
                }
            }
            refresh(&weak, &store);
        });
    }
    {
        let (store, weak) = (store.clone(), weak.clone());
        ui.on_act(move |id: SharedString| {
            let id = id.to_string();
            enum Next {
                Say(String),
                Update,
                Redraw,
            }
            let next = {
                let mut s = store.lock().unwrap();
                let Some(a) = s.find(&id).cloned() else { return };
                if a.linked {
                    // App tự thêm từ GitHub: chưa có gói cài đã kiểm tra, nên chỉ lưu và mở repo.
                    if s.catalog.get(&id).is_some() {
                        open_url(&a.repo);
                        Next::Say(format!("Đang mở {} trên GitHub…", a.name))
                    } else {
                        s.catalog.apps.push(a.clone());
                        s.preview = None;
                        s.save_linked();
                        Next::Say(format!("Đã thêm {} vào mục Từ GitHub.", a.name))
                    }
                } else if s.state.has_update(&a) {
                    Next::Update
                } else if s.state.installed.contains_key(&a.id) {
                    Next::Say(format!("Đang mở {}…", a.name))
                } else if !s.needs_ok(&a) {
                    s.pending = Some(Pending::Login { needs: a.needs });
                    Next::Redraw
                } else {
                    s.pending = Some(Pending::Confirm { id: id.clone(), via_ai: false });
                    Next::Redraw
                }
            };
            match next {
                Next::Say(m) => say(&weak, &store, m),
                Next::Update => start_install(weak.clone(), store.clone(), id, true),
                Next::Redraw => refresh(&weak, &store),
            }
        });
    }
    {
        let (store, weak) = (store.clone(), weak.clone());
        ui.on_dlg_accept(move || {
            let p = store.lock().unwrap().pending.take();
            match p {
                Some(Pending::Confirm { id, .. }) => start_install(weak.clone(), store.clone(), id, false),
                Some(Pending::Login { needs }) => {
                    {
                        let mut s = store.lock().unwrap();
                        if needs == Needs::Github {
                            s.github = true
                        } else {
                            s.hf = true
                        }
                    }
                    say(&weak, &store, "Đã đăng nhập (mô phỏng). Bấm cài lại app.".into());
                }
                None => refresh(&weak, &store),
            }
        });
    }
    {
        let (store, weak) = (store.clone(), weak.clone());
        ui.on_update_all(move || {
            let ids: Vec<String> = store.lock().unwrap().updates().iter().map(|a| a.id.clone()).collect();
            for id in ids {
                start_install(weak.clone(), store.clone(), id, true);
            }
        });
    }
    {
        let (store, weak) = (store.clone(), weak.clone());
        ui.on_ask_ai(move |text: SharedString| {
            if let Some(ui) = weak.upgrade() {
                ui.set_ask("".into());
            }
            let t = text.to_lowercase();
            let found = {
                let mut s = store.lock().unwrap();
                let id = if t.contains("ghi chú") || t.contains("vẽ") {
                    Some("pentapen".to_string())
                } else if t.contains("họp") || t.contains("biên bản") {
                    Some("sally".to_string())
                } else if t.contains("erp") || t.contains("bán hàng") || t.contains("doanh nghiệp") {
                    Some("business".to_string())
                } else {
                    s.catalog
                        .apps
                        .iter()
                        .find(|a| {
                            let first = a.name.to_lowercase();
                            let first = first.split(' ').next().unwrap_or("");
                            !first.is_empty() && t.contains(first)
                        })
                        .map(|a| a.id.clone())
                };
                match id.and_then(|id| s.catalog.get(&id).cloned()) {
                    Some(a) if !s.needs_ok(&a) => {
                        s.pending = Some(Pending::Login { needs: a.needs });
                        true
                    }
                    Some(a) => {
                        s.pending = Some(Pending::Confirm { id: a.id.clone(), via_ai: true });
                        true
                    }
                    None => false,
                }
            };
            if found {
                refresh(&weak, &store);
            } else {
                say(&weak, &store, "PentaAI chưa tìm thấy app phù hợp trong danh mục.".into());
            }
        });
    }

    // Chụp giao diện để kiểm tra (CI, tài liệu):
    //   PENTA_SNAPSHOT=out.png PENTA_SIZE=400x820 PENTA_OPEN=business penta-store
    //   Thêm: PENTA_QUERY (gõ vào ô tìm kiếm), PENTA_NAV (mở mục), PENTA_ACT, PENTA_DELAY (ms)
    if let Ok(out) = std::env::var("PENTA_SNAPSHOT") {
        if let Some((w, h)) = std::env::var("PENTA_SIZE").ok().and_then(|v| {
            let (a, b) = v.split_once('x')?;
            Some((a.parse::<f32>().ok()?, b.parse::<f32>().ok()?))
        }) {
            ui.window().set_size(slint::LogicalSize::new(w, h));
        }
        if let Ok(id) = std::env::var("PENTA_OPEN") {
            ui.invoke_open(id.into());
        }
        if let Ok(q) = std::env::var("PENTA_QUERY") {
            ui.set_query(q.as_str().into());
            ui.invoke_search(q.into());
        }
        if let Ok(key) = std::env::var("PENTA_NAV") {
            ui.invoke_go(key.into());
        }
        // PENTA_ACT=<id>: bấm nút chính của app đó sau 3 giây (vd. thêm app GitHub vừa tra)
        if let Ok(id) = std::env::var("PENTA_ACT") {
            let w = ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(3000), move || {
                if let Some(ui) = w.upgrade() {
                    ui.invoke_act(id.into());
                }
            });
        }
        let w = ui.as_weak();
        let delay = std::env::var("PENTA_DELAY").ok().and_then(|v| v.parse().ok()).unwrap_or(1500);
        slint::Timer::single_shot(Duration::from_millis(delay), move || {
            if let Some(ui) = w.upgrade() {
                match ui.window().take_snapshot() {
                    Ok(img) => {
                        let file = std::fs::File::create(&out).expect("không tạo được file ảnh");
                        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width(), img.height());
                        enc.set_color(png::ColorType::Rgba);
                        enc.set_depth(png::BitDepth::Eight);
                        enc.write_header().and_then(|mut wr| wr.write_image_data(img.as_bytes())).expect("ghi PNG lỗi");
                        eprintln!("đã chụp {out} ({}x{})", img.width(), img.height());
                    }
                    Err(e) => eprintln!("không chụp được: {e}"),
                }
            }
            let _ = slint::quit_event_loop();
        });
    }
    ui.run()
}
