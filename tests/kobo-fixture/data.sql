-- 假 Kobo 的資料庫內容（全部合成，不含任何真實書名或個人資料）；先執行 schema.sql 再執行這個檔。
-- 黑箱驗證（tests/blackbox）與需要完整 4.38 結構的 Rust 測試共用；檔案系統那一半由 fixture.py 建立。
--
-- 涵蓋：側載 kepub／epub／pdf、Google Drive 下載的書、書城書（已下載／未下載，ContentID 不是 file://）、
-- 讀到一半／讀完／未讀、在書櫃與未分類、Books/<書櫃>/ 資料夾下還沒歸櫃的書、標記刪除的書櫃與書櫃內容、
-- 同名的兩本書（比對到多本）、需要自然排序的書名（第2冊／第10冊、大小寫混排的英文）、Drive 清單裡已下載與未下載的項目、
-- 閱讀紀錄（閱讀時間、書籤、折角、筆記，在檔案最後）。

insert into content (ContentID, ContentType, MimeType, BookID, Title, ___UserID, ___PercentRead, ReadStatus,
                     IsDownloaded, ImageId, DateLastRead) values
  -- 讀到一半、在「小說」書櫃
  ('file:///mnt/onboard/Books/小說/星河旅人.kepub.epub', '6', 'application/x-kobo-epub+zip', null, '星河旅人',
   'fixture_user', 45, 1, 'true', '', '2026-01-01T00:00:00Z'),
  -- 在 Books/小說/ 但還沒歸櫃（shelve 會加入）；標題跟檔名只差一個空白（books 不算不同、不加「（標題：…）」）
  ('file:///mnt/onboard/Books/小說/霧港來信.epub', '6', 'application/epub+zip', null, '霧港 來信',
   'fixture_user', 0, 0, 'true', '', null),
  -- 讀完；Books/散文/ 對應的書櫃已標記刪除（shelve 會復原）
  ('file:///mnt/onboard/Books/散文/山居筆記.pdf', '6', 'application/pdf', null, '山居筆記',
   'fixture_user', 100, 2, 'true', '', '2026-01-01T00:00:00Z'),
  -- 標題跟檔名不同、未分類（rename 的對象）
  ('file:///mnt/onboard/Books/測試手冊.pdf', '6', 'application/pdf', null, 'Manual Draft',
   'fixture_user', 0, 0, 'true', '', null),
  ('file:///mnt/onboard/Books/測試手冊.pdf#chapter-1', '9', 'application/xhtml+xml',
   'file:///mnt/onboard/Books/測試手冊.pdf', 'Manual Draft', 'fixture_user', 0, 0, 'true', '', null),
  -- 從 Google Drive 下載的書
  ('file:///mnt/onboard/.kobo/google_drive/雲端講義.pdf', '6', 'application/pdf', null, '雲端講義',
   'fixture_user', 30, 1, 'true', '', '2026-01-01T00:00:00Z'),
  -- 檔名相同、在不同資料夾的兩本
  ('file:///mnt/onboard/Books/小說/同名之書.epub', '6', 'application/epub+zip', null, '同名之書',
   'fixture_user', 0, 0, 'true', '', null),
  ('file:///mnt/onboard/Books/散文/同名之書.epub', '6', 'application/epub+zip', null, '同名之書',
   'fixture_user', 0, 0, 'true', '', null),
  -- 「系列」書櫃：自然排序（第2冊在第10冊之前、英文不分大小寫）；ContentID 的位元組順序跟這個不同
  ('file:///mnt/onboard/Books/系列/第10冊.epub', '6', 'application/epub+zip', null, '第10冊',
   'fixture_user', 0, 0, 'true', '', null),
  ('file:///mnt/onboard/Books/系列/第2冊.epub', '6', 'application/epub+zip', null, '第2冊',
   'fixture_user', 0, 0, 'true', '', null),
  ('file:///mnt/onboard/Books/系列/Zebra.epub', '6', 'application/epub+zip', null, 'Zebra',
   'fixture_user', 0, 0, 'true', '', null),
  ('file:///mnt/onboard/Books/系列/apple.epub', '6', 'application/epub+zip', null, 'apple',
   'fixture_user', 0, 0, 'true', '', null),
  -- 書城書：已下載、未下載（含章節列）
  ('11111111-1111-4111-8111-111111111111', '6', 'application/x-kobo-epub+zip', null, '書城示範：已下載',
   'fixture_user', 0, 0, 'true', '11111111-1111-4111-8111-111111111111', null),
  ('22222222-2222-4222-8222-222222222222', '6', 'application/x-kobo-epub+zip', null, '書城示範：未下載',
   'fixture_user', 0, 0, 'false', '22222222-2222-4222-8222-222222222222', null),
  ('22222222-2222-4222-8222-222222222222!OEBPS!ch1.xhtml', '9', 'application/xhtml+xml',
   '22222222-2222-4222-8222-222222222222', '第一章', 'fixture_user', 0, 0, 'false', '', null);

insert into volume_tabs (volumeId) values
  ('11111111-1111-4111-8111-111111111111'),
  ('22222222-2222-4222-8222-222222222222');

insert into Shelf (CreationDate, Id, InternalName, LastModified, Name, Type, _IsDeleted, _IsVisible, _IsSynced,
                   _SyncTime, LastAccessed) values
  ('2026-01-01T00:00:00Z', 'shelf-0', '小說', '2026-01-01T00:00:00Z', '小說', 'UserTag', 'false', 'true', 'true',
   '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
  ('2026-01-01T00:00:00Z', 'shelf-1', '旅行', '2026-01-01T00:00:00Z', '旅行', 'UserTag', 'false', 'true', 'true',
   '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
  ('2026-01-01T00:00:00Z', 'shelf-4', '系列', '2026-01-01T00:00:00Z', '系列', 'UserTag', 'false', 'true', 'true',
   '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
  ('2026-01-01T00:00:00Z', 'shelf-2', '散文', '2026-01-01T00:00:00Z', '散文', 'UserTag', 'true', 'true', 'true',
   '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
  ('2026-01-01T00:00:00Z', 'shelf-3', '舊書櫃', '2026-01-01T00:00:00Z', '舊書櫃', 'UserTag', 'true', 'true', 'true',
   '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');

insert into ShelfContent (ShelfName, ContentId, DateModified, _IsDeleted, _IsSynced) values
  ('小說', 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub', '2026-01-01T00:00:00Z', 'false', 'true'),
  ('小說', 'file:///mnt/onboard/Books/小說/同名之書.epub', '2026-01-01T00:00:00Z', 'false', 'true'),
  ('旅行', 'file:///mnt/onboard/.kobo/google_drive/雲端講義.pdf', '2026-01-01T00:00:00Z', 'false', 'true'),
  ('旅行', '11111111-1111-4111-8111-111111111111', '2026-01-01T00:00:00Z', 'false', 'true'),
  ('旅行', '22222222-2222-4222-8222-222222222222', '2026-01-01T00:00:00Z', 'false', 'true'),
  ('系列', 'file:///mnt/onboard/Books/系列/第10冊.epub', '2026-01-01T00:00:00Z', 'false', 'true'),
  ('系列', 'file:///mnt/onboard/Books/系列/第2冊.epub', '2026-01-01T00:00:00Z', 'false', 'true'),
  ('系列', 'file:///mnt/onboard/Books/系列/Zebra.epub', '2026-01-01T00:00:00Z', 'false', 'true'),
  ('系列', 'file:///mnt/onboard/Books/系列/apple.epub', '2026-01-01T00:00:00Z', 'false', 'true'),
  ('舊書櫃', 'file:///mnt/onboard/Books/散文/山居筆記.pdf', '2026-01-01T00:00:00Z', 'true', 'true');

-- Path 接在 file:///mnt/onboard/.kobo/google_drive 後面就是下載後的 ContentID
insert into GDriveItem (Id, Json, Path) values
  ('drive-0', '{}', '/雲端講義.pdf'),
  ('drive-1', '{}', '/待下載/遠方.epub');

-- 閱讀紀錄（reading-log）：累計閱讀秒數、最後閱讀時間（有 Z 與不帶時區兩種寫法）、作者，
-- 以及星河旅人的章節列（ContentType 9，VolumeIndex 是章節順序）與書籤：折角（只有前後文）、畫線、
-- 帶 Markdown 字元的筆記、被隱藏的畫線（不列出）；雲端講義的折角對不到章節列；書城書只有畫線、沒有閱讀時間。
update content set TimeSpentReading = 7530, DateLastRead = '2026-03-02T21:15:00Z', Attribution = '林小雨'
  where ContentID = 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub';
update content set TimeSpentReading = 3600, DateLastRead = '2026-02-10T08:30:00.000', FirstTimeReading = 'false'
  where ContentID = 'file:///mnt/onboard/Books/散文/山居筆記.pdf';

insert into content (ContentID, ContentType, MimeType, BookID, Title, ___UserID, VolumeIndex) values
  ('file:///mnt/onboard/Books/小說/星河旅人.kepub.epub!OEBPS!ch1.xhtml', '9', 'application/xhtml+xml',
   'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub', '第一章 啟航', 'fixture_user', 1),
  ('file:///mnt/onboard/Books/小說/星河旅人.kepub.epub!OEBPS!ch2.xhtml', '9', 'application/xhtml+xml',
   'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub', '第二章 星港', 'fixture_user', 2);

insert into Bookmark (BookmarkID, VolumeID, ContentID, StartContainerPath, StartContainerChildIndex, StartOffset,
                      EndContainerPath, EndContainerChildIndex, EndOffset, Text, Annotation, DateCreated,
                      ChapterProgress, Hidden, ContextString, Type) values
  ('bookmark-1', 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub',
   'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub!OEBPS!ch2.xhtml', 'span#kobo\.3\.1', -99, 0,
   'span#kobo\.3\.1', -99, 0, '港口的燈一盞盞亮起，
像是替遠行的人送別。', null, '2026-03-01T10:00:00.000', 0.25, 'false', null, 'highlight'),
  ('bookmark-2', 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub',
   'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub!OEBPS!ch1.xhtml', 'span#kobo\.12\.1', -99, 0,
   'span#kobo\.12\.1', -99, 0, null, null, '2026-02-20T09:00:00Z', 0.4, 'false', '她把地圖摺好，收進外套口袋', 'dogear'),
  ('bookmark-3', 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub',
   'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub!OEBPS!ch2.xhtml', 'span#kobo\.8\.2', -99, 0,
   'span#kobo\.8\.2', -99, 5, '航線圖', '*重點*：對照 [附錄] 的 #3 航線', '2026-03-02T21:00:00.000', 0.6, 'false', null,
   'note'),
  ('bookmark-4', 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub',
   'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub!OEBPS!ch1.xhtml', 'span#kobo\.2\.1', -99, 0,
   'span#kobo\.2\.1', -99, 0, '已刪掉的畫線', null, '2026-02-01T00:00:00.000', 0.1, 'true', null, 'highlight'),
  ('bookmark-5', 'file:///mnt/onboard/.kobo/google_drive/雲端講義.pdf',
   'file:///mnt/onboard/.kobo/google_drive/雲端講義.pdf#page-12', '', 0, 0, '', 0, 0, null, null,
   '2026-01-01T00:00:00.000', 0.5, 'false', null, 'dogear'),
  ('bookmark-6', '11111111-1111-4111-8111-111111111111', '11111111-1111-4111-8111-111111111111!OEBPS!ch3.xhtml',
   'span#kobo\.1\.1', -99, 0, 'span#kobo\.1\.1', -99, 0, '書城書的一段畫線', null, '2026-01-15T12:00:00.000', 0,
   'false', null, 'highlight');

-- 書籍資料（edit-meta、mark-read／mark-unread）：作者（書列與章節列都有值）、出版社、語言、讀音、ISBN 欄放 epub 的識別碼
-- （真機上常見的 urn:uuid）、系列（同一系列兩本，SeriesID 不是系列名稱）、檔案大小與建立日期。
-- 沒有系列的書 SeriesNumberFloat 是 0.0（跟真機一樣）。
update content set SeriesNumberFloat = 0.0 where ContentType = '6';
update content set Attribution = 'Draft Author', Publisher = '測試出版社', Language = 'zh', titleKana = 'まにゅある',
                   attributionKana = 'どらふと', ___FileSize = 52428800, DateCreated = '2026-01-05T10:20:30'
  where ContentID = 'file:///mnt/onboard/Books/測試手冊.pdf';
update content set Attribution = 'Draft Author' where ContentID = 'file:///mnt/onboard/Books/測試手冊.pdf#chapter-1';
update content set ISBN = 'urn:uuid:00000000-0000-4000-8000-000000000001', Description = '一段簡介。
第二行。', ChapterIDBookmarked = 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub!OEBPS!ch2.xhtml',
                   FirstTimeReading = 'false'
  where ContentID = 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub';
update content set Series = '星際', SeriesID = 'series-0001', SeriesNumber = '2', SeriesNumberFloat = 2.0
  where ContentID = 'file:///mnt/onboard/Books/系列/第2冊.epub';
update content set Series = '星際', SeriesID = 'series-0001', SeriesNumber = '10', SeriesNumberFloat = 10.0
  where ContentID = 'file:///mnt/onboard/Books/系列/第10冊.epub';

-- 生字本（notes 的 words）：真機（韌體 4.38）的 WordList 是空的，欄位照 schema 合成。
-- 有書的、書庫裡沒有這本書的、沒記錄書的（VolumeId null）；DictSuffix 有「-en」也有空的。
insert into WordList (Text, VolumeId, DictSuffix, DateCreated) values
  ('serendipity', 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub', '-en', '2026-03-03T08:00:00.000'),
  ('航標', 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub', '', '2026-03-04T08:00:00.000'),
  ('ephemeral', 'file:///mnt/onboard/Books/已刪除.epub', '-en', '2026-02-10T08:00:00.000'),
  ('lighthouse', null, '-en', '2026-01-20T08:00:00.000');
