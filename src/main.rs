//! Hai kho ứng dụng của PentaOS trong một file chạy:
//!   penta-store             Penta Store: app của hệ sinh thái Penta
//!   penta-store --frappe    Frappe Store: app trên nền Frappe
//!   penta-store update      cho penta-update gọi theo lịch (không mở giao diện)
//!
//! Biến môi trường: PENTA_THEME=light dùng nền sáng, PENTA_STORE_OFFLINE=1 không gọi GitHub.
//! Chụp giao diện để kiểm tra: PENTA_SNAPSHOT=ra.png PENTA_SIZE=1280x860
//! [PENTA_OPEN=<id> | PENTA_NAV=<nhóm> | PENTA_QUERY=<chữ>] [PENTA_SCROLL=<px>]
mod catalog;
mod github;
mod system;

use catalog::{Action, App, Catalog, Category, Kind};
use github::Repo;
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};
use system::Status;

slint::include_modules!();
include!(concat!(env!("OUT_DIR"), "/assets.rs"));

/// Tin từ các luồng nền gửi về giao diện.
enum Msg {
    Status(HashMap<String, Status>),
    Repos(Vec<Repo>),
    Job(String),
    Toast(String),
}

/// Việc chờ người dùng bấm đồng ý.
#[derive(Clone)]
enum Job {
    Add { name: String, parts: Vec<String> },
    Start,
    FrappeAdd { name: String, app: String, requires: String },
    FrappeStart,
    FrappeRemove { name: String, app: String },
}

struct Store {
    kind: Kind,
    catalog: Catalog,
    status: HashMap<String, Status>,
    repos: HashMap<String, Repo>,
    images: HashMap<String, Image>,
    nav: String,
    query: String,
    detail: Option<String>,
    pending: Option<Job>,
    job_running: bool,
    toast_until: Option<Instant>,
    tx: Sender<Msg>,
}

/// Giải mã ảnh nhúng, thu nhỏ về `max` điểm ảnh nếu lớn hơn.
fn decode(name: &str, max: u32) -> Option<Image> {
    let mut img = image::load_from_memory(asset(name)?).ok()?;
    if img.width().max(img.height()) > max {
        img = img.resize(max, max, image::imageops::FilterType::Lanczos3);
    }
    let img = img.into_rgba8();
    Some(Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&img, img.width(), img.height())))
}

impl Store {
    fn image(&mut self, name: String, max: u32) -> Option<Image> {
        if !self.images.contains_key(&name) {
            self.images.insert(name.clone(), decode(&name, max)?);
        }
        self.images.get(&name).cloned()
    }

    fn status(&self, app: &App) -> Status {
        self.status.get(&app.id).copied().unwrap_or(Status::Unknown)
    }

    /// Chữ trên nút chính, có phải nút nổi bật không, và ghi chú trạng thái.
    fn button(&self, app: &App) -> (&'static str, bool, &'static str) {
        match (&app.action, self.status(app)) {
            (Action::Desktop { .. }, Status::Ready) => ("Mở", false, "Đã cài"),
            (Action::Desktop { .. }, _) if app.repo.is_empty() => ("Cách cài", false, "Chưa có trên máy"),
            (Action::Desktop { .. }, _) => ("Tải về", true, ""),
            (Action::Suite { .. } | Action::Frappe { .. }, Status::Ready) => ("Mở", false, "Đang chạy"),
            (Action::Suite { .. } | Action::Frappe { .. }, Status::Stopped) => ("Khởi động", false, "Đã cài, đang dừng"),
            (Action::Suite { .. }, Status::Update) => ("Cập nhật", true, "Có bản mới"),
            (Action::Suite { .. }, _) if system::penta_suite().is_some() => ("Cài đặt", true, ""),
            (Action::Frappe { .. }, _) if system::penta_frappe().is_some() => ("Cài đặt", true, ""),
            _ => ("Xem trên GitHub", false, ""),
        }
    }

    fn item(&mut self, app: &App) -> AppItem {
        let icon = self.image(format!("icons/{}.png", app.id), 256).or_else(|| self.image("icons/repo.png".into(), 256));
        let cover = self.image(format!("shots/{}-thumb.jpg", app.id), 640);
        let (action, main, note) = self.button(app);
        let repo = app.repo_key().and_then(|k| self.repos.get(&k));
        AppItem {
            id: app.id.as_str().into(),
            name: app.name.as_str().into(),
            developer: match (app.developer.as_str(), self.kind) {
                ("", Kind::Penta) => "PenTaEcosystem".into(),
                ("", Kind::Frappe) => "Frappe Technologies".into(),
                (d, _) => d.into(),
            },
            category: self.catalog.label(&app.category).into(),
            summary: app.summary.as_str().into(),
            description: app.description.as_str().into(),
            features: ModelRc::new(VecModel::from(app.features.iter().map(SharedString::from).collect::<Vec<_>>())),
            license: app.license.as_str().into(),
            repo: app.repo.as_str().into(),
            site: app.site.as_str().into(),
            requires: app.requires.as_str().into(),
            stars: repo.filter(|r| r.stargazers_count > 0).map(|r| github::stars(r.stargazers_count)).unwrap_or_default().into(),
            pushed: repo.and_then(|r| r.pushed_at.as_deref()).map(github::day).unwrap_or_default().into(),
            icon: icon.unwrap_or_default(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
            action: action.into(),
            main,
            removable: matches!(app.action, Action::Frappe { .. }) && matches!(self.status(app), Status::Ready | Status::Stopped),
            installed: matches!(self.status(app), Status::Ready | Status::Stopped | Status::Update),
            note: if note.is_empty() && app.experimental { "Thử nghiệm".into() } else { note.into() },
            experimental: app.experimental,
        }
    }

    fn items(&mut self, apps: &[App]) -> ModelRc<AppItem> {
        ModelRc::new(VecModel::from(apps.iter().map(|a| self.item(a)).collect::<Vec<_>>()))
    }

    fn installed(&self) -> Vec<App> {
        let on = |a: &&App| matches!(self.status(a), Status::Ready | Status::Stopped | Status::Update);
        self.catalog.apps.iter().filter(on).cloned().collect()
    }

    fn in_category(&self, key: &str) -> Vec<App> {
        self.catalog.apps.iter().filter(|a| a.category == key).cloned().collect()
    }

    /// Thêm repo mới của hệ sinh thái Penta vào nhóm riêng.
    fn add_repos(&mut self, repos: Vec<Repo>) {
        if self.kind == Kind::Penta {
            let found: Vec<App> = github::new_repos(&self.catalog, &repos)
                .into_iter()
                .map(|r| App {
                    id: format!("gh-{}", r.name.to_lowercase()),
                    name: r.name.clone(),
                    category: "new".into(),
                    summary: r.description.clone().unwrap_or_else(|| "Chưa có mô tả trên GitHub.".into()),
                    description: "Repo mới của PenTaEcosystem, Store tự tìm thấy trên GitHub.".into(),
                    features: vec![],
                    license: "Xem trên GitHub".into(),
                    developer: String::new(),
                    repo: r.html_url.clone(),
                    site: String::new(),
                    requires: String::new(),
                    experimental: false,
                    action: Action::Link,
                })
                .collect();
            if !found.is_empty() && !self.catalog.categories.iter().any(|c| c.key == "new") {
                self.catalog.categories.push(Category { key: "new".into(), label: "Mới trên GitHub".into() });
            }
            self.catalog.apps.extend(found);
        }
        self.repos = repos.into_iter().map(|r| (r.full_name.to_lowercase(), r)).collect();
    }
}

fn render(ui: &AppWindow, s: &mut Store) {
    let nav = |key: &str, label: &str, count: usize| NavItem { key: key.into(), label: label.into(), count: count as i32 };
    let mut navs = vec![nav("home", "Khám phá", s.catalog.apps.len())];
    navs.extend(s.catalog.categories.iter().map(|c| nav(&c.key, &c.label, s.in_category(&c.key).len())));
    navs.push(nav("installed", "Đã cài", s.installed().len()));
    ui.set_nav(ModelRc::new(VecModel::from(navs)));
    ui.set_nav_key(s.nav.as_str().into());

    let query = s.query.trim().to_string();
    let groups: Vec<(String, String, Vec<App>)> = if !query.is_empty() {
        let hits = s.catalog.search(&query).into_iter().cloned().collect();
        vec![(format!("Kết quả cho “{query}”"), String::new(), hits)]
    } else if s.nav == "home" {
        s.catalog.categories.clone().into_iter().map(|c| (c.label, c.key.clone(), s.in_category(&c.key))).collect()
    } else if s.nav == "installed" {
        vec![("Đã cài".into(), String::new(), s.installed())]
    } else {
        vec![(s.catalog.label(&s.nav).to_string(), s.nav.clone(), s.in_category(&s.nav))]
    };
    let sections: Vec<Section> = groups
        .into_iter()
        .filter(|(_, _, apps)| !apps.is_empty())
        .map(|(title, key, apps)| Section { title: title.into(), key: key.into(), apps: s.items(&apps) })
        .collect();
    ui.set_sections(ModelRc::new(VecModel::from(sections)));
    ui.set_empty_text(
        if query.is_empty() { "Chưa có app nào ở đây.".to_string() } else { format!("Không tìm thấy app nào khớp “{query}”.") }.into(),
    );
    let featured: Vec<App> = s.catalog.featured.iter().filter_map(|id| s.catalog.get(id)).cloned().collect();
    let featured = s.items(&featured);
    ui.set_featured(featured);

    let detail = s.detail.as_deref().and_then(|id| s.catalog.get(id)).cloned();
    ui.set_in_detail(detail.is_some() && query.is_empty());
    if let Some(app) = detail {
        ui.set_detail(s.item(&app));
        let near: Vec<App> = s.in_category(&app.category).into_iter().filter(|a| a.id != app.id).take(4).collect();
        ui.set_similar(s.items(&near));
    }
    ui.set_dlg_open(s.pending.is_some());
    match &s.pending {
        Some(Job::Add { name, parts }) => {
            ui.set_dlg_title(format!("Cài {name}?").into());
            ui.set_dlg_body(
                format!(
                    "Store sẽ mở cửa sổ dòng lệnh và chạy penta-suite để cài: {}. Việc này tải vài GB, có thể hỏi mật khẩu quản trị. Phần đã cài và dữ liệu cũ được giữ nguyên.",
                    parts.join(", ")
                )
                .into(),
            );
            ui.set_dlg_ok("Cài đặt".into());
        }
        Some(Job::Start) => {
            ui.set_dlg_title("Khởi động Penta Business?".into());
            ui.set_dlg_body("App này chạy chung trong bộ Penta Business, nên toàn bộ dịch vụ đã cài của bộ sẽ được bật.".into());
            ui.set_dlg_ok("Khởi động".into());
        }
        Some(Job::FrappeAdd { name, requires, .. }) => {
            let with = if requires.is_empty() { String::new() } else { format!(" {requires} sẽ được cài kèm.") };
            ui.set_dlg_title(format!("Cài {name}?").into());
            ui.set_dlg_body(
                format!("Store sẽ clone mã nguồn về thư mục ~/Frappe rồi mở Claude Code để AI deploy lên máy này.{with} Lần đầu tải khoảng 2 GB, chiếm khoảng 8 GB ổ đĩa và có tính lượt dùng AI. App và dữ liệu đã có được giữ nguyên.").into(),
            );
            ui.set_dlg_ok("Cài đặt".into());
        }
        Some(Job::FrappeStart) => {
            ui.set_dlg_title("Khởi động Frappe?".into());
            ui.set_dlg_body("Các app Frappe chạy chung một máy chủ, nên mọi app đã cài sẽ cùng được bật.".into());
            ui.set_dlg_ok("Khởi động".into());
        }
        Some(Job::FrappeRemove { name, .. }) => {
            ui.set_dlg_title(format!("Gỡ {name}?").into());
            ui.set_dlg_body(
                format!("{name} và dữ liệu của nó sẽ bị xoá, kèm mã nguồn đã tải và bộ nhớ đệm Docker. Dữ liệu được sao lưu trước vào ~/Frappe/_sao-luu. Nếu đây là app Frappe cuối cùng, cả máy chủ Frappe cũng được gỡ.").into(),
            );
            ui.set_dlg_ok("Gỡ cài đặt".into());
        }
        None => {}
    }
}

fn toast(ui: &AppWindow, s: &mut Store, text: &str) {
    ui.set_toast(text.into());
    s.toast_until = Some(Instant::now() + Duration::from_secs(5));
}

fn report(ui: &AppWindow, s: &mut Store, r: anyhow::Result<()>, ok: &str) {
    match r {
        Ok(()) => toast(ui, s, ok),
        Err(e) => toast(ui, s, &format!("{e:#}")),
    }
}

/// Bấm nút chính của một app.
fn act(ui: &AppWindow, s: &mut Store, id: &str) {
    let Some(app) = s.catalog.get(id).cloned() else { return };
    let status = s.status(&app);
    match &app.action {
        Action::Desktop { id } if status == Status::Ready => {
            report(ui, s, system::launch_desktop(id), &format!("Đang mở {}…", app.name))
        }
        Action::Desktop { .. } if app.repo.is_empty() => {
            toast(ui, s, &format!("{} đi kèm PentaOS. Chạy lại ~/pentaos-shell/install.sh để cài.", app.name))
        }
        Action::Desktop { .. } => {
            report(ui, s, system::open_url(&format!("{}/releases", app.repo)), "Đang mở trang tải về…")
        }
        Action::Suite { url, .. } | Action::Frappe { url, .. } if status == Status::Ready => {
            report(ui, s, system::open_url(url), &format!("Đang mở {}…", app.name))
        }
        Action::Suite { .. } if system::penta_suite().is_some() => {
            if s.job_running {
                toast(ui, s, "Đang có một việc chạy. Chờ xong rồi thử lại.");
                return;
            }
            let Action::Suite { parts, .. } = &app.action else { return };
            if status == Status::Stopped && parts.as_slice() == ["crm"] {
                report(ui, s, system::crm_start(), "Đang khởi động CRM thoại…");
                return;
            }
            s.pending = Some(if status == Status::Stopped {
                Job::Start
            } else {
                Job::Add { name: app.name.clone(), parts: parts.clone() }
            });
            render(ui, s);
        }
        Action::Frappe { app: key, .. } if system::penta_frappe().is_some() => {
            if s.job_running {
                toast(ui, s, "Đang có một việc chạy. Chờ xong rồi thử lại.");
                return;
            }
            s.pending = Some(if status == Status::Stopped {
                Job::FrappeStart
            } else {
                Job::FrappeAdd { name: app.name.clone(), app: key.clone(), requires: app.requires.clone() }
            });
            render(ui, s);
        }
        _ => report(ui, s, system::open_url(&app.repo), "Đang mở GitHub…"),
    }
}

/// Bấm "Gỡ cài đặt": hỏi lại trước khi chạy.
fn uninstall(ui: &AppWindow, s: &mut Store, id: &str) {
    let Some(app) = s.catalog.get(id).cloned() else { return };
    let Action::Frappe { app: key, .. } = &app.action else { return };
    if s.job_running {
        toast(ui, s, "Đang có một việc chạy. Chờ xong rồi thử lại.");
        return;
    }
    s.pending = Some(Job::FrappeRemove { name: app.name.clone(), app: key.clone() });
    render(ui, s);
}

fn run_job(tx: Sender<Msg>, job: Job) {
    std::thread::spawn(move || {
        let (start, result, done) = match &job {
            Job::Add { name, parts } => {
                let label = format!("Đang cài {name}");
                let _ = tx.send(Msg::Job(format!("{label}…")));
                let r = system::suite_add(parts, |p| {
                    let _ = tx.send(Msg::Job(format!("{label}: {p}")));
                });
                (label, r, format!("{name} đã cài xong."))
            }
            Job::Start => {
                let label = "Đang khởi động Penta Business".to_string();
                let _ = tx.send(Msg::Job(format!("{label}…")));
                (label, system::suite_start(), "Đã gửi lệnh khởi động. Dịch vụ cần một hai phút để sẵn sàng.".into())
            }
            Job::FrappeAdd { name, app, .. } => {
                let label = format!("Đang cài {name}");
                let _ = tx.send(Msg::Job(format!("{label}…")));
                let r = system::frappe_add(app, |p| {
                    let _ = tx.send(Msg::Job(format!("{label}: {p}")));
                });
                (label, r, format!("{name} đã cài xong. Tài khoản đăng nhập: chạy penta-frappe password"))
            }
            Job::FrappeRemove { name, app } => {
                let label = format!("Đang gỡ {name}");
                let _ = tx.send(Msg::Job(format!("{label}…")));
                let r = system::frappe_remove(app, |p| {
                    let _ = tx.send(Msg::Job(format!("{label}: {p}")));
                });
                (label, r, format!("Đã gỡ {name}."))
            }
            Job::FrappeStart => {
                let label = "Đang khởi động Frappe".to_string();
                let _ = tx.send(Msg::Job(format!("{label}…")));
                (label, system::frappe_start(), "Đã gửi lệnh khởi động. Chờ khoảng một phút để sẵn sàng.".into())
            }
        };
        let _ = tx.send(Msg::Job(String::new()));
        let _ = tx.send(Msg::Toast(match result {
            Ok(()) => done,
            Err(e) => format!("{start}: lỗi. {e:#}"),
        }));
    });
}

fn start_background(kind: Kind, catalog: &Catalog, tx: &Sender<Msg>) {
    let (apps, t) = (catalog.apps.clone(), tx.clone());
    std::thread::spawn(move || loop {
        let map = apps.iter().map(|a| (a.id.clone(), system::status(a))).collect();
        if t.send(Msg::Status(map)).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_secs(4));
    });
    let (catalog, t) = (catalog.clone(), tx.clone());
    std::thread::spawn(move || {
        let cache = github::cached(kind);
        let fresh = cache.as_ref().is_some_and(|(_, f)| *f);
        let offline = std::env::var_os("PENTA_STORE_OFFLINE").is_some();
        if !fresh && !offline {
            match github::fetch(kind, &catalog) {
                Ok(r) => {
                    let _ = t.send(Msg::Repos(r));
                    return;
                }
                Err(e) => eprintln!("không lấy được thông tin GitHub: {e:#}"),
            }
        }
        if let Some((r, _)) = cache {
            let _ = t.send(Msg::Repos(r));
        }
    });
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "update") {
        // App trong Store tự cập nhật qua bản phát hành riêng hoặc penta-suite; không có gì để làm ngầm.
        println!("NONE");
        return Ok(());
    }
    let kind = if args.iter().any(|a| a == "--frappe") { Kind::Frappe } else { Kind::Penta };
    let catalog = kind.catalog();
    let dark = !std::env::var("PENTA_THEME").is_ok_and(|v| v.eq_ignore_ascii_case("light"));

    let ui = AppWindow::new()?;
    slint::set_xdg_app_id(kind.app_id())?;
    ui.global::<T>().set_dark(dark);
    ui.invoke_set_dark(dark);
    if kind == Kind::Frappe {
        ui.global::<T>().set_accent(slint::Color::from_rgb_u8(0x0b, 0x6b, 0xcb));
        ui.global::<T>().set_on_accent(slint::Color::from_rgb_u8(0xff, 0xff, 0xff));
    }
    ui.set_store_name(catalog.name.as_str().into());
    ui.set_tagline(catalog.tagline.as_str().into());
    ui.set_other_name(kind.other().catalog().name.into());
    ui.set_store_icon(decode(&format!("icons/{}.png", kind.app_id()), 256).unwrap_or_default());

    let (tx, rx) = channel();
    let status = catalog.apps.iter().map(|a| (a.id.clone(), system::status(a))).collect();
    start_background(kind, &catalog, &tx);
    let store = Rc::new(RefCell::new(Store {
        kind,
        catalog,
        status,
        repos: HashMap::new(),
        images: HashMap::new(),
        nav: "home".into(),
        query: String::new(),
        detail: None,
        pending: None,
        job_running: false,
        toast_until: None,
        tx,
    }));
    render(&ui, &mut store.borrow_mut());

    // Mỗi callback: lấy giao diện và trạng thái rồi chạy hàm.
    let with = |f: fn(&AppWindow, &mut Store, &str)| {
        let (weak, store) = (ui.as_weak(), store.clone());
        move |arg: SharedString| {
            if let Some(ui) = weak.upgrade() {
                f(&ui, &mut store.borrow_mut(), &arg);
            }
        }
    };
    ui.on_go(with(|ui, s, key| {
        s.nav = key.into();
        s.query.clear();
        s.detail = None;
        ui.set_query("".into());
        render(ui, s);
        ui.invoke_scroll_top();
    }));
    ui.on_open(with(|ui, s, id| {
        s.detail = Some(id.into());
        s.query.clear();
        ui.set_query("".into());
        let shots = |max| (1..=8).map_while(|i| decode(&format!("shots/{id}-{i}.jpg"), max)).collect::<Vec<Image>>();
        ui.set_shot(0);
        ui.set_thumbs(ModelRc::new(VecModel::from(shots(264))));
        ui.set_shots(ModelRc::new(VecModel::from(shots(1280))));
        render(ui, s);
        ui.invoke_scroll_top();
    }));
    ui.on_search(with(|ui, s, q| {
        s.query = q.into();
        render(ui, s);
        ui.invoke_scroll_top();
    }));
    ui.on_act(with(act));
    ui.on_uninstall(with(uninstall));
    ui.on_link(with(|ui, s, url| report(ui, s, system::open_url(url), "Đang mở trình duyệt…")));
    let back = with(|ui, s, _| {
        s.detail = None;
        render(ui, s);
        ui.invoke_scroll_top();
    });
    ui.on_back(move || back("".into()));
    let other = with(|ui, s, _| {
        let k = s.kind.other();
        report(ui, s, system::launch_desktop(k.app_id()), "Đang mở…")
    });
    ui.on_other(move || other("".into()));
    let cancel = with(|ui, s, _| {
        s.pending = None;
        render(ui, s);
    });
    ui.on_dlg_cancel(move || cancel("".into()));
    let accept = with(|ui, s, _| {
        if let Some(job) = s.pending.take() {
            s.job_running = true;
            run_job(s.tx.clone(), job);
        }
        render(ui, s);
    });
    ui.on_dlg_accept(move || accept("".into()));

    let pump = slint::Timer::default();
    {
        let (weak, store) = (ui.as_weak(), store.clone());
        pump.start(slint::TimerMode::Repeated, Duration::from_millis(200), move || {
            let Some(ui) = weak.upgrade() else { return };
            let s = &mut *store.borrow_mut();
            let mut dirty = false;
            while let Ok(m) = rx.try_recv() {
                match m {
                    Msg::Status(new) => {
                        dirty |= new != s.status;
                        s.status = new;
                    }
                    Msg::Repos(r) => {
                        s.add_repos(r);
                        dirty = true;
                    }
                    Msg::Job(text) => {
                        s.job_running = !text.is_empty();
                        ui.set_job(text.into());
                    }
                    Msg::Toast(t) => toast(&ui, s, &t),
                }
            }
            if dirty {
                render(&ui, s);
            }
            if s.toast_until.is_some_and(|t| Instant::now() > t) {
                s.toast_until = None;
                ui.set_toast("".into());
            }
        });
    }

    if let Ok(out) = std::env::var("PENTA_SNAPSHOT") {
        snapshot(&ui, out);
    }
    ui.run()?;
    Ok(())
}

/// Chụp giao diện ra PNG rồi thoát (penta-update dùng để thử bản mới trước khi thay).
fn snapshot(ui: &AppWindow, out: String) {
    let var = |k: &str| std::env::var(k).ok();
    if let Some((w, h)) = var("PENTA_SIZE").and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))
    }) {
        ui.window().set_size(slint::LogicalSize::new(w, h));
    }
    if let Some(v) = var("PENTA_NAV") {
        ui.invoke_go(v.into());
    }
    if let Some(v) = var("PENTA_OPEN") {
        ui.invoke_open(v.into());
    }
    if let Some(v) = var("PENTA_QUERY") {
        ui.set_query(v.as_str().into());
        ui.invoke_search(v.into());
    }
    let weak = ui.as_weak();
    let scroll = var("PENTA_SCROLL").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    slint::Timer::single_shot(Duration::from_millis(1200), move || {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_scroll_to(scroll);
        }
    });
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(2000), move || {
        if let Some(ui) = weak.upgrade() {
            match ui.window().take_snapshot() {
                Ok(b) => {
                    if let Err(e) = image::save_buffer(&out, b.as_bytes(), b.width(), b.height(), image::ColorType::Rgba8) {
                        eprintln!("không ghi được ảnh: {e}");
                    }
                }
                Err(e) => eprintln!("không chụp được: {e}"),
            }
        }
        let _ = slint::quit_event_loop();
    });
}
