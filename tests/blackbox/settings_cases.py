"""黑箱案例：裝置設定（settings）列出與改 Kobo eReader.conf。

只顯示白名單裡的鍵、其他鍵只算個數；寫入只換掉要改的那一行的值，其餘位元組（Qt 跳脫、@Variant、@ByteArray、空行）
完全不變；備份在 XDG_DATA_HOME 的 kobo-management/backups/conf/（0600）；警示級的 AIRPLANE_MODE 要 --confirm-warning；
不在白名單、只顯示、檔案裡沒有的鍵與不對的值是用法錯誤；上次中斷的暫存檔讀寫都拒絕。
"""

import stat
from collections.abc import Sequence
from pathlib import Path
from typing import Final

import fixture as fx
from cases import OK, REFUSED, USAGE, dry_then_apply, golden_case
from harness import Case, Checks, Environment, volume_only

CONF_BACKUP_DIR: Final = "conf"
STAGING_SUFFIX: Final = ".kobo-writing"


def conf_path(environment: Environment) -> Path:
    return environment.fixture.volume / fx.KOBO_CONF


def conf_backups(environment: Environment) -> list[Path]:
    directory = environment.fixture.backups_root / CONF_BACKUP_DIR
    return sorted(directory.iterdir()) if directory.is_dir() else []


def changed_lines(environment: Environment, checks: Checks, replacements: Sequence[tuple[str, str]]) -> None:
    """裝置上的設定檔應恰好是原本的內容換掉這幾行（逐位元組比對）"""
    expected = fx.KOBO_CONF_TEXT
    for old, new in replacements:
        expected = expected.replace(f"\n{old}\n", f"\n{new}\n", 1)
    checks.equal("設定檔除了改的行應逐位元組相同", conf_path(environment).read_bytes(), expected.encode(fx.ENCODING))


def set_applies_only_the_lines(environment: Environment, checks: Checks) -> None:
    before = environment.snapshot()
    completed = dry_then_apply(environment, checks, ("settings", "set", "AutoSleepMinutes=5", "showProgressBar=false"))
    checks.exit_code(completed, OK)
    changed_lines(environment, checks, (("AutoSleepMinutes=10", "AutoSleepMinutes=5"), ("showProgressBar=true", "showProgressBar=false")))
    others = [
        key
        for key, value in volume_only(before).files.items()
        if not key.endswith(fx.KOBO_CONF) and environment.snapshot().files.get(key) != value
    ]
    checks.equal("其他檔案都不應改變", others, [])
    checks.require("資料表應不變", before.tables == environment.snapshot().tables, completed.describe())
    backups = conf_backups(environment)
    checks.equal("應有一份備份", len(backups), 1)
    if backups:
        checks.equal("備份是寫入前的內容", backups[0].read_bytes(), fx.KOBO_CONF_TEXT.encode(fx.ENCODING))
        checks.equal("備份權限 0600", stat.S_IMODE(backups[0].stat().st_mode), 0o600)
    checks.contains("stdout", completed.stdout, "已備份設定檔", completed)
    checks.contains("stdout", completed.stdout, "Kobo 才會讀到新的值", completed)
    leftovers = [path.name for path in environment.fixture.volume.rglob(f"*{STAGING_SUFFIX}")]
    checks.equal("不應留下暫存檔", leftovers, [])


def airplane_needs_confirmation(environment: Environment, checks: Checks) -> None:
    arguments = ("settings", "set", "AIRPLANE_MODE=true")
    dry_run = environment.kobo(*arguments)
    checks.exit_code(dry_run, OK)
    checks.contains("dry-run 提示", dry_run.stdout, "--confirm-warning", dry_run)
    refused = environment.kobo(*arguments, "--apply")
    checks.exit_code(refused, REFUSED)
    checks.contains("拒絕時印出警示", refused.stderr, "連上網路同步", refused)
    checks.contains("dry-run 印出警示", dry_run.stdout, "連上網路同步", dry_run)
    checks.equal("沒確認時設定檔不變", conf_path(environment).read_bytes(), fx.KOBO_CONF_TEXT.encode(fx.ENCODING))
    checks.equal("沒確認時不備份", conf_backups(environment), [])
    confirmed = environment.kobo(*arguments, "--apply", "--confirm-warning")
    checks.exit_code(confirmed, OK)
    changed_lines(environment, checks, (("AIRPLANE_MODE=false", "AIRPLANE_MODE=true"),))


def rejected_requests(environment: Environment, checks: Checks) -> None:
    """不在白名單、只顯示、檔案裡沒有的鍵與不對的值：用法錯誤，一次列出，什麼都不寫"""
    before = environment.snapshot()
    completed = environment.kobo(
        "settings", "set", "note=1", "readingLineHeight=2", "AutoOffMinutes", "readingRightMargin=3", "--apply"
    )
    checks.exit_code(completed, USAGE)
    completed = environment.kobo(
        "settings", "set", "note=1", "readingLineHeight=2", "readingRightMargin=3", "ShowBookCover=yes", "--apply"
    )
    checks.exit_code(completed, USAGE)
    for needle in ("note 不在可改的設定裡", "readingLineHeight：這一版只顯示", "readingRightMargin：Kobo 的設定檔裡沒有這個鍵", "ShowBookCover：要是 true 或 false"):
        checks.contains("stderr", completed.stderr, needle, completed)
    checks.unchanged("被拒絕的 settings set", before, environment.snapshot())


def same_value_writes_nothing(environment: Environment, checks: Checks) -> None:
    before = environment.snapshot()
    completed = environment.kobo("settings", "set", "readingFontSize=12", "--apply")
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, "設定沒有變化，不寫入", completed)
    checks.unchanged("值相同的 settings set", before, environment.snapshot())


def interrupted_write_refused(environment: Environment, checks: Checks) -> None:
    staging = conf_path(environment).with_name(conf_path(environment).name + STAGING_SUFFIX)
    staging.write_bytes(b"[Reading]\n")
    before = environment.snapshot()
    for arguments in (("settings", "list"), ("settings", "set", "readingFontSize=14", "--apply")):
        completed = environment.kobo(*arguments)
        checks.exit_code(completed, REFUSED)
        checks.contains("stderr", completed.stderr, "上次寫入 Kobo 的設定檔時被中斷", completed)
    checks.unchanged("有暫存檔時的 settings", before, environment.snapshot())


SETTINGS_CASES: Final[Sequence[Case]] = (
    Case("--apply：settings set 只換掉改的行、備份 0600", set_applies_only_the_lines),
    Case("AIRPLANE_MODE 是警示級：要 --confirm-warning", airplane_needs_confirmation),
    Case("異常：不在白名單、只顯示、檔案裡沒有的鍵與不對的值", rejected_requests),
    Case("值相同：不寫入、不備份", same_value_writes_nothing),
    Case("上次寫入設定檔中斷：讀寫都拒絕", interrupted_write_refused),
    golden_case("settings", ("settings", "list")),
)
