"""黑箱案例：受管理的資料夾（fonts 自訂字型、screensaver 螢幕保護程式圖片）的列出、加入與移回 Mac。

兩個資料夾共用同一套實作，案例也盡量對兩者都跑：加入後檔案逐位元組相同、其他檔案（含 .kobo/fonts.sqlite 與資料庫）
都不變；fonts/kobo/ 不能寫也不能移除；同名不覆蓋；空間不足時複製前就拒絕；寫入後提醒退出 USB。
"""

import shutil
from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Final

import fixture as fx
from cases import FAILED, OK, REFUSED, USAGE, dry_then_apply, golden_case
from harness import Case, Checks, Completed, Environment, Snapshot, file_digest

FIRMWARE_FONT: Final = "fonts/kobo/Placeholder-Regular.ttf"
FIRMWARE_FONT_NAME: Final = "Placeholder-Regular.ttf"
STAGING_SUFFIX: Final = ".kobo-writing"
EJECT: Final = "退出"
REMOVED_DIR: Final = "kobo-removed"


def source(environment: Environment, name: str) -> Path:
    return environment.fixture.sources / name


def added_files(before: Snapshot, after: Snapshot) -> dict[str, str]:
    return {key: value for key, value in after.files.items() if key not in before.files}


def require_only(checks: Checks, before: Snapshot, after: Snapshot, expected: Mapping[str, str], completed: Completed) -> None:
    """新增的恰好是 expected（路徑 → sha256），原有的檔案（含 fonts.sqlite、資料庫）與資料表逐位元組不變"""
    checks.equal("新增的檔案應恰好是預期（內容逐位元組相同）", added_files(before, after), dict(expected))
    changed = [key for key, value in before.files.items() if after.files.get(key) != value]
    checks.equal("原有的檔案都不應改變或消失", changed, [])
    checks.require("資料表應不變", before.tables == after.tables, completed.describe())


def require_no_staging(environment: Environment, checks: Checks) -> None:
    leftovers = [path.name for path in environment.fixture.volume.rglob(f"*{STAGING_SUFFIX}")]
    checks.equal("不應留下暫存檔", leftovers, [])


# ── 加入 ────────────────────────────────────────────────────


def add_case(command: str, names: Sequence[str], directory: str) -> Case:
    def run(environment: Environment, checks: Checks) -> None:
        before = environment.snapshot()
        arguments = (command, "add", *(str(source(environment, name)) for name in names))
        completed = dry_then_apply(environment, checks, arguments)
        checks.exit_code(completed, OK)
        expected = {f"volume/{directory}/{name}": file_digest(source(environment, name)) for name in names}
        require_only(checks, before, environment.snapshot(), expected, completed)
        require_no_staging(environment, checks)
        checks.contains("stdout", completed.stdout, EJECT, completed)

    return Case(f"--apply：{command} add 複製後逐位元組相同、其他檔案不變", run)


def screensaver_folder_created(environment: Environment, checks: Checks) -> None:
    """.kobo/screensaver 不存在時建立"""
    shutil.rmtree(environment.fixture.volume / fx.SCREENSAVER_DIR)
    completed = environment.kobo("screensaver", "add", str(source(environment, fx.SOURCE_JPEG_NAME)), "--apply")
    checks.exit_code(completed, OK)
    copied = environment.fixture.volume / fx.SCREENSAVER_DIR / fx.SOURCE_JPEG_NAME
    checks.require("應建立資料夾並複製", copied.is_file(), completed.describe())


def oversized_image_hint(environment: Environment, checks: Checks) -> None:
    """比螢幕大很多的圖片只提示、照樣原樣複製"""
    huge = str(source(environment, fx.HUGE_PNG_NAME))
    dry_run = environment.kobo("screensaver", "add", huge)
    checks.exit_code(dry_run, OK)
    checks.contains("dry-run", dry_run.stdout, "大很多", dry_run)
    completed = environment.kobo("screensaver", "add", huge, "--apply")
    checks.exit_code(completed, OK)
    copied = environment.fixture.volume / fx.SCREENSAVER_DIR / fx.HUGE_PNG_NAME
    checks.require(
        "應原樣複製", copied.is_file() and file_digest(copied) == file_digest(source(environment, fx.HUGE_PNG_NAME))
    )


def same_name_needs_confirmation(environment: Environment, checks: Checks) -> None:
    """同名而內容不同：沒有 --keep-both 時拒絕且什麼都不複製；有 --keep-both 時另存新名稱，原檔不變"""
    colliding = str(source(environment, "FixtureSerif-Regular.ttf"))
    other = str(source(environment, "FixtureSans-Regular.ttf"))
    before = environment.snapshot()
    dry_run = environment.kobo("fonts", "add", colliding, other)
    checks.exit_code(dry_run, OK)
    checks.contains("dry-run", dry_run.stdout, "--keep-both", dry_run)
    refused = environment.kobo("fonts", "add", colliding, other, "--apply")
    checks.exit_code(refused, REFUSED)
    checks.contains("stderr", refused.stderr, "不會覆蓋", refused)
    checks.unchanged("沒有 --keep-both", before, environment.snapshot())
    kept = environment.kobo("fonts", "add", colliding, other, "--apply", "--keep-both")
    checks.exit_code(kept, OK)
    expected = {
        "volume/fonts/FixtureSerif-Regular (2).ttf": file_digest(Path(colliding)),
        "volume/fonts/FixtureSans-Regular.ttf": file_digest(Path(other)),
    }
    require_only(checks, before, environment.snapshot(), expected, kept)


def same_content_skipped(environment: Environment, checks: Checks) -> None:
    """同名且內容相同：略過，不另存一份"""
    duplicate = environment.fixture.home.parent / "dup" / "FixtureSerif-Bold.ttf"
    duplicate.parent.mkdir()
    shutil.copy(environment.fixture.volume / "fonts/FixtureSerif-Bold.ttf", duplicate)
    before = environment.snapshot()
    completed = environment.kobo("fonts", "add", str(duplicate), "--apply")
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, "略過", completed)
    checks.unchanged("內容相同的同名檔", before, environment.snapshot())


def insufficient_space(environment: Environment, checks: Checks) -> None:
    """比剩餘空間大的檔案（稀疏檔，不佔實際空間）：複製前就拒絕（exit 3），Kobo 上什麼都沒多"""
    free = shutil.disk_usage(environment.fixture.volume).free
    for command, name in (("fonts", "巨大字型.ttf"), ("screensaver", "巨大圖片.png")):
        big = environment.fixture.home.parent / "big" / name
        big.parent.mkdir(exist_ok=True)
        with big.open("wb") as handle:
            handle.truncate(free + 1024**3)
        before = environment.snapshot()
        for extra in ((), ("--apply",)):
            completed = environment.kobo(command, "add", str(big), *extra)
            checks.exit_code(completed, REFUSED)
            checks.contains("stderr", completed.stderr, "空間不足", completed)
        checks.unchanged(f"{command} add（空間不足）", before, environment.snapshot())


def rejected_formats(environment: Environment, checks: Checks) -> None:
    """不是 ttf／otf（或 png／jpg）是用法錯誤；副檔名對但內容不是字型是一般錯誤；都不寫入"""
    before = environment.snapshot()
    for arguments, code, needle in (
        (("fonts", "add", str(source(environment, fx.WOFF_NAME))), USAGE, ".ttf、.otf"),
        (("fonts", "add", str(source(environment, fx.SOURCE_JPEG_NAME))), USAGE, ".ttf、.otf"),
        (("screensaver", "add", str(source(environment, "FixtureSans-Regular.ttf"))), USAGE, ".png"),
        (("fonts", "add", str(source(environment, fx.BROKEN_FONT_NAME))), FAILED, "不是有效的字型檔"),
    ):
        completed = environment.kobo(*arguments, "--apply")
        checks.exit_code(completed, code)
        checks.contains("stderr", completed.stderr, needle, completed)
    checks.unchanged("格式不符", before, environment.snapshot())


# ── fonts/kobo/ ──────────────────────────────────────────────


def firmware_fonts_protected(environment: Environment, checks: Checks) -> None:
    """fonts/kobo/ 的內建字型：list 不列；不論怎麼指定都不能移除（exit 3）；同名的字型只會加到 fonts/ 第一層"""
    listed = environment.kobo("fonts", "list")
    checks.exit_code(listed, OK)
    checks.require("list 不應列出內建字型", FIRMWARE_FONT_NAME not in listed.stdout, listed.describe())
    before = environment.snapshot()
    for name in (FIRMWARE_FONT_NAME, f"kobo/{FIRMWARE_FONT_NAME}", FIRMWARE_FONT, "kobo"):
        for extra in ((), ("--apply",)):
            completed = environment.kobo("fonts", "remove", name, *extra)
            checks.exit_code(completed, REFUSED)
            checks.contains("stderr", completed.stderr, "內建", completed)
    checks.unchanged("移除內建字型", before, environment.snapshot())
    same_name = environment.fixture.home.parent / "same" / FIRMWARE_FONT_NAME
    same_name.parent.mkdir()
    shutil.copy(source(environment, "FixtureSans-Regular.ttf"), same_name)
    completed = environment.kobo("fonts", "add", str(same_name), "--apply")
    checks.exit_code(completed, OK)
    expected = {f"volume/fonts/{FIRMWARE_FONT_NAME}": file_digest(same_name)}
    require_only(checks, before, environment.snapshot(), expected, completed)


# ── 移回 Mac ─────────────────────────────────────────────────


def remove_case(command: str, relative: str) -> Case:
    def run(environment: Environment, checks: Checks) -> None:
        volume = environment.fixture.volume
        digest = file_digest(volume / relative)
        name = relative.rsplit("/", 1)[-1]
        before = environment.snapshot()
        completed = dry_then_apply(environment, checks, (command, "remove", name))
        checks.exit_code(completed, OK)
        checks.require("Kobo 上的檔案應刪除", not (volume / relative).exists(), completed.describe())
        moved = sorted((environment.fixture.home / REMOVED_DIR).glob(f"*/{command}/{name}"))
        checks.equal("應移到 ~/kobo-removed/<日期>/ 且內容相同", [file_digest(path) for path in moved], [digest])
        after = environment.snapshot()
        others = [
            key
            for key, value in before.files.items()
            if key != f"volume/{relative}" and after.files.get(key) != value
        ]
        checks.equal("其他檔案（含 fonts.sqlite、fonts/kobo/）都不變", others, [])
        checks.require("資料表應不變", before.tables == after.tables)
        checks.equal("不放進 .Trashes", [key for key in added_files(before, after) if ".Trashes" in key], [])
        checks.contains("stdout", completed.stdout, EJECT, completed)

    return Case(f"--apply：{command} remove 移回 Mac 的 ~/kobo-removed", run)


def reading_font_warning(environment: Environment, checks: Checks) -> None:
    """移除目前的閱讀字型前警告；不在使用中的字型沒有警告"""
    in_use = environment.kobo("fonts", "remove", "FixtureSerif-Bold.ttf")
    checks.exit_code(in_use, OK)
    checks.contains("dry-run", in_use.stdout, "目前的閱讀字型", in_use)
    environment.kobo("fonts", "add", str(source(environment, "FixtureSans-Regular.ttf")), "--apply")
    unused = environment.kobo("fonts", "remove", "FixtureSans-Regular.ttf")
    checks.exit_code(unused, OK)
    checks.require("沒在使用的字型不應警告", "注意" not in unused.stdout, unused.describe())


def unknown_name(environment: Environment, checks: Checks) -> None:
    before = environment.snapshot()
    completed = environment.kobo("screensaver", "remove", "沒有這張.png", "--apply")
    checks.exit_code(completed, FAILED)
    checks.contains("stderr", completed.stderr, "沒有這張.png", completed)
    checks.unchanged("找不到的檔名", before, environment.snapshot())


# ── 螢幕保護程式圖片改檔名 ──────────────────────────────────


def screensaver_names(environment: Environment) -> list[str]:
    return sorted(path.name for path in (environment.fixture.volume / fx.SCREENSAVER_DIR).iterdir())


def rename_keeps_content(environment: Environment, checks: Checks) -> None:
    """改名後內容逐位元組相同、副檔名保留，._ 檔一起改，其他檔案與資料庫不變"""
    folder = environment.fixture.volume / fx.SCREENSAVER_DIR
    old = Path(fx.SCREENSAVER_IMAGE).name
    (folder / f"._{old}").write_bytes(b"appledouble")
    before = environment.snapshot()
    digest = file_digest(folder / old)
    completed = dry_then_apply(environment, checks, ("screensaver", "rename", old, "星空"))
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, f"{old} → 星空.png", completed)
    checks.contains("stdout", completed.stdout, EJECT, completed)
    checks.equal("改名後的檔案", screensaver_names(environment), ["._星空.png", "星空.png"])
    checks.equal("內容逐位元組相同", file_digest(folder / "星空.png"), digest)
    after = environment.snapshot()
    checks.require("資料表應不變", before.tables == after.tables, completed.describe())
    others = {key: value for key, value in before.files.items() if fx.SCREENSAVER_DIR not in key}
    checks.equal("其他檔案不變", {key: after.files.get(key) for key in others}, others)
    require_no_staging(environment, checks)


def rename_case_only(environment: Environment, checks: Checks) -> None:
    """只改大小寫（Kobo 的 FAT 不分大小寫）也要成立；名稱沒變則是錯誤"""
    old = Path(fx.SCREENSAVER_IMAGE).name
    same = environment.kobo("screensaver", "rename", old, old.removesuffix(".png"), "--apply")
    checks.exit_code(same, FAILED)
    checks.contains("stderr", same.stderr, "一樣", same)
    environment.kobo("screensaver", "rename", old, "night", "--apply")
    renamed = environment.kobo("screensaver", "rename", "night.png", "NIGHT", "--apply")
    checks.exit_code(renamed, OK)
    checks.contains("stdout", renamed.stdout, "只改大小寫", renamed)
    checks.equal("只改了大小寫", screensaver_names(environment), ["NIGHT.png"])
    require_no_staging(environment, checks)


def rename_refused(environment: Environment, checks: Checks) -> None:
    old = Path(fx.SCREENSAVER_IMAGE).name
    (environment.fixture.volume / fx.SCREENSAVER_DIR / "MOON.png").write_bytes(b"moon")
    before = environment.snapshot()
    for arguments, code, needle in (
        (("screensaver", "rename", old, "moon"), REFUSED, "MOON.png"),
        (("screensaver", "rename", old, "a:b"), FAILED, "「:」"),
        (("screensaver", "rename", old, "結尾."), FAILED, "結尾"),
        (("screensaver", "rename", old, ".隱藏"), FAILED, "句點開頭"),
        (("screensaver", "rename", "沒有這張.png", "新"), FAILED, "沒有這張.png"),
        (("fonts", "rename", "FixtureSerif-Bold.ttf", "新"), USAGE, "只有螢幕保護程式圖片"),
    ):
        completed = environment.kobo(*arguments, "--apply")
        checks.exit_code(completed, code)
        checks.contains("stderr", completed.stderr, needle, completed)
    checks.unchanged("改名被拒絕", before, environment.snapshot())


# ── 中斷與其他 ────────────────────────────────────────────────


def interrupted_add_cleaned(environment: Environment, checks: Checks) -> None:
    """上次中斷留下的暫存檔：list 提示，下次加入時刪掉"""
    leftover = environment.fixture.volume / "fonts" / f"FixtureSans-Regular.ttf{STAGING_SUFFIX}"
    leftover.write_bytes(b"partial")
    listed = environment.kobo("fonts", "list")
    checks.contains("list", listed.stdout, "上次中斷留下的暫存檔", listed)
    completed = environment.kobo("fonts", "add", str(source(environment, "FixtureSans-Regular.ttf")), "--apply")
    checks.exit_code(completed, OK)
    checks.require("暫存檔應刪除", not leftover.exists(), completed.describe())
    checks.contains("stdout", completed.stdout, "已刪除上次中斷留下的暫存檔", completed)
    copied = environment.fixture.volume / "fonts/FixtureSans-Regular.ttf"
    checks.equal("加入的檔案內容相同", file_digest(copied), file_digest(source(environment, "FixtureSans-Regular.ttf")))


def missing_volume(environment: Environment, checks: Checks) -> None:
    missing = environment.fixture.home.parent / "沒有這台"
    for arguments in (("fonts", "list"), ("screensaver", "add", str(source(environment, fx.SOURCE_JPEG_NAME)))):
        completed = environment.kobo(*arguments, volume=missing)
        checks.exit_code(completed, FAILED)
        checks.contains("stderr", completed.stderr, "找不到", completed)


MANAGED_CASES: Final[Sequence[Case]] = (
    add_case("fonts", ("FixtureSans-Regular.ttf", "FixtureSans-BoldItalic.otf"), "fonts"),
    add_case("screensaver", (fx.SOURCE_JPEG_NAME,), fx.SCREENSAVER_DIR),
    Case("--apply：screensaver add 在沒有資料夾時建立", screensaver_folder_created),
    Case("--apply：比螢幕大很多的圖片只提示、照樣複製", oversized_image_hint),
    Case("同名而內容不同：要 --keep-both 確認，另存新名稱、不覆蓋", same_name_needs_confirmation),
    Case("同名且內容相同：略過", same_content_skipped),
    Case("異常：空間不足時複製前就拒絕", insufficient_space),
    Case("異常：格式不符或不是字型", rejected_formats),
    Case("fonts/kobo/ 不列出、不能移除、不會寫入", firmware_fonts_protected),
    remove_case("fonts", "fonts/FixtureSerif-Bold.ttf"),
    remove_case("screensaver", fx.SCREENSAVER_IMAGE),
    Case("移除目前的閱讀字型前警告", reading_font_warning),
    Case("異常：移除不存在的檔案", unknown_name),
    Case("--apply：screensaver rename 改名、副檔名保留、._ 一起改", rename_keeps_content),
    Case("--apply：screensaver rename 只改大小寫也成立", rename_case_only),
    Case("異常：screensaver rename 同名（不分大小寫）、不合法名稱、找不到、字型不能改名", rename_refused),
    Case("上次中斷留下的暫存檔：提示並在下次寫入時刪掉", interrupted_add_cleaned),
    Case("異常：Kobo 路徑不存在（fonts、screensaver）", missing_volume),
    golden_case("fonts", ("fonts", "list")),
    golden_case("screensaver", ("screensaver", "list")),
)
