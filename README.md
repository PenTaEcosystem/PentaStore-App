# Penta Store và Frappe Store

Hai kho ứng dụng của PentaOS, chạy native bằng Rust + [Slint](https://slint.dev), dùng chung một mã nguồn:

| Ứng dụng | Lệnh | Nội dung |
| --- | --- | --- |
| **Penta Store** | `penta-store` | App của hệ sinh thái Penta |
| **Frappe Store** | `penta-store --frappe` | App mã nguồn mở trên nền Frappe: ERPNext, Frappe HR, CRM, Helpdesk… |

## Chạy

```sh
cargo run --release              # Penta Store
cargo run --release -- --frappe  # Frappe Store
cargo test
```

## Thêm một app

1. Thêm một mục vào `catalog/penta.json` hoặc `catalog/frappe.json`.
2. Đặt icon vuông tại `assets/icons/<id>.png` (256 px).
3. Đặt ảnh chụp tại `assets/shots/<id>-1.jpg`, `-2.jpg`… (rộng 1280 px) và ảnh bìa `assets/shots/<id>-thumb.jpg` (rộng 640 px).

Icon và ảnh được nhúng vào file chạy khi dựng. `cargo test` báo lỗi nếu thiếu icon, hoặc app Frappe thiếu ảnh.

Trường `action` quyết định nút chính:

| `kind` | Ý nghĩa |
| --- | --- |
| `desktop` | App có file `<id>.desktop` trên máy: mở được ngay. Chưa có thì mở trang tải về |
| `suite` | Thành phần của Penta Business: cài bằng `penta-suite`, nhận biết đang chạy hay đang dừng qua cổng trong `url` |
| `frappe` | App chạy trên máy chủ Frappe dùng chung: `penta-frappe ai <app>` clone mã về `~/Frappe/<app>` rồi mở AI để deploy. `<app>` phải có trong bảng `APPS` của `scripts/penta-frappe` |
| `link` | Chưa cài tự động được: mở trang GitHub |

## Cài app Frappe

Nút **Cài đặt** ghi `scripts/penta-frappe` (nhúng trong file chạy) ra `~/.local/bin/penta-frappe` rồi gọi nó. Cần Arch hoặc bản phát hành dùng `pacman` để tự cài Docker, cùng Konsole, git và Python 3. Có Claude Code thì AI deploy và xử lý lỗi, không có thì chạy thẳng bộ cài.

| Lệnh | Việc |
| --- | --- |
| `penta-frappe status` | Đã cài gì, có đang chạy không |
| `penta-frappe password` | Địa chỉ và tài khoản đăng nhập |
| `penta-frappe start`, `stop` | Bật, tắt máy chủ (không tự bật khi mở máy) |
| `penta-frappe remove <app>` | Sao lưu vào `~/Frappe/_sao-luu` rồi gỡ app, image và bộ nhớ đệm |

Máy chủ chỉ nghe ở `127.0.0.1:8090`. Lần cài đầu tải khoảng 2 GB và chiếm khoảng 8 GB ổ đĩa.

## Tự cập nhật thông tin

Số sao và ngày cập nhật lấy từ API GitHub, nhớ lại 6 giờ. Penta Store còn tự hiện repo mới của PenTaEcosystem; gắn topic `penta-store-hide` cho repo nào không muốn hiện.

## Biến môi trường

| Biến | Ý nghĩa |
| --- | --- |
| `PENTA_THEME=light` | Nền sáng (mặc định nền tối) |
| `PENTA_STORE_OFFLINE=1` | Không gọi GitHub |
| `PENTA_SNAPSHOT=ra.png` | Chụp giao diện rồi thoát, xem thêm trong `src/main.rs` |

## Nguồn ảnh

Logo và ảnh chụp app Frappe lấy từ repo chính thức của từng dự án, thuộc về tác giả của chúng. Dự án này không phải sản phẩm của Frappe Technologies. Icon Webshop, PentaMath, pentaTTS và PentaAutoCLI do PentaOS vẽ. Ảnh PentaFlow và PentaStudio chụp giao diện thật với dữ liệu mẫu.

## Giấy phép

MIT
