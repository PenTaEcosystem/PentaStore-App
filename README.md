# Penta Store App

Ứng dụng Penta Store của PentaOS: kho app chạy native (Rust + [Slint](https://slint.dev)), giao diện đen trắng, theme sáng mặc định.

Danh mục, schema và mẫu `penta.toml` nằm ở repo [PentaStore](https://github.com/PenTaEcosystem/PentaStore). Repo này chỉ chứa ứng dụng.

## Tính năng

- Danh mục app có chữ ký ed25519, file tải về được so SHA-256.
- Tự đồng bộ với GitHub:
  - tự tìm repo mới của PenTaEcosystem;
  - tự làm mới tên, mô tả, số sao, README và bản phát hành mới nhất;
  - dùng ETag nên mỗi lần làm mới chỉ tải phần đã đổi;
  - có nút "Làm mới".
- Dán link repo GitHub vào ô tìm kiếm để xem và thêm app chưa có trong danh mục.
- Tìm kiếm không dấu, ưu tiên đúng tên sản phẩm.
- Tự đổi bố cục: thanh bên trên máy tính, thanh tab dưới trên màn hình hẹp.

## Chạy

```sh
cargo run --release
```

Chưa cấu hình gì thì app dùng danh mục mẫu `data/demo-index.json`, và việc cài chỉ là mô phỏng.

## Biến môi trường

| Biến | Ý nghĩa |
| --- | --- |
| `PENTA_STORE_INDEX`, `PENTA_STORE_PUBKEY` | URL `index.json` và khóa ed25519 (hex) của danh mục thật |
| `PENTA_STORE_REAL=1` | Cài thật (chỉ trên Linux) |
| `PENTA_STORE_OWNERS` | Các tài khoản GitHub để tự tìm repo, cách nhau bằng dấu phẩy. Mặc định `PenTaEcosystem` |
| `PENTA_STORE_REFRESH_MIN` | Số phút giữa hai lần làm mới. Mặc định 30, hoặc 180 khi không đăng nhập GitHub |
| `PENTA_STORE_OFFLINE=1` | Không gọi GitHub |
| `PENTA_THEME=dark` | Dùng theme tối |
| `GITHUB_TOKEN` / `GH_TOKEN` | Token GitHub. Nếu không có, app dùng `gh auth token`. Cần token để đọc repo riêng và để mỗi lần kiểm tra không tốn lượt gọi API |

Muốn một repo không hiện trong Store thì gắn topic `penta-store-hide` cho repo đó.

## Cấu trúc

- `core/`: thư viện `penta-store-core`, gồm danh mục, chữ ký, cài đặt và GitHub API (kèm bộ đệm ETag).
- `ui/`: ứng dụng `penta-store` dùng Slint.
- `data/`: danh mục mẫu.

## Giấy phép

MIT
