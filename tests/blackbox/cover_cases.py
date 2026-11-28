"""黑箱案例：cover 子命令（換書封：只覆寫 .kobo-images 的封面快取，不改書檔與資料庫）。

換封面後三種尺寸都是 JPEG、尺寸等比例放進各自的框；原本的快取檔備份到 XDG_DATA_HOME 的 kobo-management/backups/covers/（0600），
再換一次不覆蓋備份；還原後 Kobo 上的檔案回到換封面前的樣子（原本沒有的刪掉）、備份刪掉。書城書與不是圖片的檔案拒絕。
"""

import struct
from collections.abc import Sequence
from pathlib import Path
from typing import Final

import fixture as fx
from cases import FAILED, OK, dry_then_apply
from harness import Case, Checks, Environment, file_digest, volume_only

BOOK: Final = fx.READING_KEPUB
# 300×450 的圖放進各尺寸的框
EXPECTED_SIZES: Final = {"N3_FULL": (1248, 1872), "N3_LIBRARY_FULL": (353, 530), "N3_LIBRARY_GRID": (149, 223)}
COVERS_BACKUP: Final = "covers"
JPEG_START: Final = b"\xff\xd8"
START_OF_FRAME: Final = (0xC0, 0xC1, 0xC2)


def jpeg_size(data: bytes) -> tuple[int, int] | None:
    """讀 JPEG 的 SOF 區段取得（寬, 高）；不是 JPEG 時 None"""
    if not data.startswith(JPEG_START):
        return None
    index = 2
    while index + 9 < len(data):
        marker, length = data[index + 1], struct.unpack(">H", data[index + 2 : index + 4])[0]
        if marker in START_OF_FRAME:
            height, width = struct.unpack(">HH", data[index + 5 : index + 9])
            return width, height
        index += 2 + length
    return None


def cache_file(environment: Environment, kind: str) -> Path:
    return environment.fixture.volume / fx.cover_cache(BOOK, kind)


def cover_image(environment: Environment) -> str:
    return str(environment.fixture.sources / fx.SOURCE_COVER_NAME)


def backup_folders(environment: Environment) -> list[Path]:
    root = environment.fixture.backups_root / COVERS_BACKUP
    return sorted(root.iterdir()) if root.is_dir() else []


def set_then_restore(environment: Environment, checks: Checks) -> None:
    before = environment.snapshot()
    originals = {kind: cache_file(environment, kind).read_bytes() for kind in fx.COVER_KINDS[:2]}
    completed = dry_then_apply(environment, checks, ("cover", "set", BOOK, cover_image(environment)))
    checks.exit_code(completed, OK)
    for needle in ("還原", "回到原封面", "退出"):
        checks.contains("stdout", completed.stdout, needle, completed)
    sizes = {kind: jpeg_size(cache_file(environment, kind).read_bytes()) for kind in fx.COVER_KINDS}
    checks.equal("三種尺寸都是 JPEG、等比例放進框", sizes, EXPECTED_SIZES)
    after = environment.snapshot()
    checks.require("資料庫應不變", before.tables == after.tables, completed.describe())
    changed = sorted(key for key, value in volume_only(before).files.items() if after.files.get(key) != value)
    expected_changed = sorted(f"volume/{fx.cover_cache(BOOK, kind)}" for kind in fx.COVER_KINDS[:2])
    checks.equal("Kobo 上只有封面快取改變（書檔、資料庫不變）", changed, expected_changed)
    folders = backup_folders(environment)
    checks.equal("備份一份", len(folders), 1)
    for kind, data in originals.items():
        backup = folders[0] / f"{kind}.parsed" if folders else Path()
        checks.require(f"{kind} 的備份內容是原本的快取", backup.is_file() and backup.read_bytes() == data)
        checks.equal(f"{kind} 的備份權限", backup.stat().st_mode & 0o777 if backup.is_file() else None, 0o600)
    checks.require("原本沒有的尺寸不備份", not any((folder / "N3_LIBRARY_GRID.parsed").exists() for folder in folders))

    again = environment.kobo("cover", "set", BOOK, cover_image(environment), "--apply")
    checks.exit_code(again, OK)
    checks.contains("再換一次沿用原封面備份", again.stdout, "沿用", again)

    restored = dry_then_apply(environment, checks, ("cover", "restore", BOOK))
    checks.exit_code(restored, OK)
    final = volume_only(environment.snapshot())
    checks.equal("還原後 Kobo 跟換封面前相同", final.files, volume_only(before).files)
    checks.equal("還原後刪掉備份", backup_folders(environment), [])
    checks.require(
        "原本沒有的尺寸刪掉", not cache_file(environment, "N3_LIBRARY_GRID").exists(), restored.describe()
    )


def show_lists_cache_files(environment: Environment, checks: Checks) -> None:
    completed = environment.kobo("cover", "show", BOOK)
    checks.exit_code(completed, OK)
    for needle in ("N3_LIBRARY_GRID 不存在", fx.cover_cache(BOOK, "N3_FULL"), "原封面備份：沒有"):
        checks.contains("stdout", completed.stdout, needle, completed)


def refused(arguments: Sequence[str], needle: str) -> Case:
    def run(environment: Environment, checks: Checks) -> None:
        before = environment.snapshot()
        full = tuple(argument.replace("<image>", cover_image(environment)) for argument in arguments)
        for apply in ((), ("--apply",)):
            completed = environment.kobo(*full, *apply)
            checks.exit_code(completed, FAILED)
            checks.contains("stderr", completed.stderr, needle, completed)
        checks.unchanged(f"kobo {' '.join(arguments[:2])}", before, environment.snapshot())

    return Case(f"異常：cover {' '.join(arguments[1:2])} 拒絕（{needle}）", run)


def not_an_image(environment: Environment, checks: Checks) -> None:
    before = environment.snapshot()
    text = str(environment.fixture.sources / fx.GB18030_NAME)
    completed = environment.kobo("cover", "set", BOOK, text, "--apply")
    checks.exit_code(completed, FAILED)
    checks.contains("stderr", completed.stderr, "JPEG、PNG", completed)
    checks.unchanged("kobo cover set（不是圖片）", before, environment.snapshot())
    digest = file_digest(environment.fixture.volume / BOOK)
    checks.equal("書檔不變", digest, before.files.get(f"volume/{BOOK}"))


COVER_CASES: Final[Sequence[Case]] = (
    Case("--apply：cover set 覆寫三種尺寸、備份原封面，restore 換回原樣", set_then_restore),
    Case("cover show 列出快取檔與備份", show_lists_cache_files),
    refused(("cover", "set", fx.STORE_DOWNLOADED_TITLE, "<image>"), "書城"),
    refused(("cover", "restore", BOOK), "沒有原封面的備份"),
    Case("異常：cover set 的圖片不是 JPEG／PNG", not_an_image),
)
