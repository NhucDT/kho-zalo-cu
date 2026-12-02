# Kho Zalo cũ

Bản sửa từ thanghd960/zalo-local (my-zalo) để xem ảnh, video, tệp Zalo PC cũ trên Windows.

Đã sửa:
- Tự tìm kho ở `X:\Zalo Data` / `X:\ZaloData` (mọi ổ), rồi `%APPDATA%\ZaloData`. Ép đường dẫn: biến môi trường `KHOZALO_ROOT`.
- Đọc cấu trúc Zalo PC Windows: `media\<tài khoản>\ZaloDownloads\{picture,video,file,voice}\<hội thoại>[_group]`; tên lấy từ `message\Database\_production\Storage.db`.
- Danh sách xếp theo dung lượng (lớn nhất trước).
- Nút **🗑 Bỏ**: dời toàn bộ media của cuộc trò chuyện vào `<kho>\_cho-xoa\` (không xóa thật).
- Bản cài Windows (NSIS, cài cho người dùng hiện tại) do GitHub Actions build.
