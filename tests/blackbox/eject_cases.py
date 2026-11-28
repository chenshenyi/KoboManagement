"""黑箱案例：eject（退出 Kobo）。diskutil 換成 PATH 上的假程式（harness.FAKE_DISKUTIL），記下每次呼叫的參數。

--volume 底下沒有 .kobo 資料夾（不是 Kobo）就拒絕、不呼叫 diskutil；只對外接、可退出磁碟的掛載點呼叫 diskutil eject，從不帶強制退出的參數；內建磁碟拒絕（結束碼 3）、
diskutil 退出失敗時印出它的原因（結束碼 1）；有上次寫入中斷的暫存檔時沒帶 --ignore-interrupted 就拒絕、連 diskutil 都不呼叫。
不改任何檔案，也不需要 --apply。
"""

from collections.abc import Sequence
from pathlib import Path
from typing import Final

from cases import FAILED, OK, REFUSED
from harness import (
    DISKUTIL_LOG,
    EJECT_SUCCEEDS,
    FAKE_DISKUTIL_TEMPLATE,
    Case,
    Checks,
    Environment,
)

EJECTED: Final = "已退出，可以拔掉 USB"
INTERNAL_DISKUTIL: Final = FAKE_DISKUTIL_TEMPLATE.format(external="false", eject=EJECT_SUCCEEDS)
DISSENT: Final = "Unmount of disk4 failed: at least one volume could not be unmounted\nUnmount was dissented by PID 4242 (/usr/bin/tail)"
BUSY_DISKUTIL: Final = FAKE_DISKUTIL_TEMPLATE.format(external="true", eject=f"printf '%s\\n' '{DISSENT}' >&2; exit 1")
DATABASE_STAGING: Final = ".kobo/KoboReader.sqlite.kobo-writing"
CONF_STAGING: Final = ".kobo/Kobo/Kobo eReader.conf.kobo-writing"
COVER_STAGING: Final = ".kobo-images/12/34/星河 - N3_FULL.parsed.kobo-writing"


def diskutil_calls(environment: Environment) -> list[str]:
    log = environment.fixture.home.parent / "fake-bin" / DISKUTIL_LOG
    return log.read_text(encoding="utf-8").splitlines() if log.is_file() else []


def volume_path(environment: Environment) -> str:
    """eject 傳給 diskutil 的是解析過符號連結的路徑（暫存目錄的 /var → /private/var）"""
    return str(Path(environment.fixture.volume).resolve())


def ejects(environment: Environment, checks: Checks) -> None:
    before = environment.snapshot()
    completed = environment.kobo("eject")
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, EJECTED, completed)
    volume = volume_path(environment)
    checks.equal("只查一次、一般退出一次（不強制）", diskutil_calls(environment), [f"info -plist {volume}", f"eject {volume}"])
    checks.unchanged("kobo eject", before, environment.snapshot())


def internal_disk_refused(environment: Environment, checks: Checks) -> None:
    completed = environment.kobo("eject", diskutil=INTERNAL_DISKUTIL)
    checks.exit_code(completed, REFUSED)
    checks.contains("stderr", completed.stderr, "內建磁碟", completed)
    checks.equal("不呼叫 diskutil eject", [call for call in diskutil_calls(environment) if call.startswith("eject")], [])


def not_a_mount_point_refused(environment: Environment, checks: Checks) -> None:
    """--volume 是 Kobo 裡的子資料夾（為了走到掛載點的檢查，裡面放一個 .kobo）：diskutil 回報的掛載點不是它"""
    books = environment.fixture.volume / "Books"
    (books / ".kobo").mkdir(exist_ok=True)
    template = FAKE_DISKUTIL_TEMPLATE.replace('"$3"', f'"{volume_path(environment)}"')
    completed = environment.kobo("eject", volume=books, diskutil=template.format(external="true", eject=EJECT_SUCCEEDS))
    checks.exit_code(completed, REFUSED)
    checks.contains("stderr", completed.stderr, "不是磁碟的掛載點", completed)
    checks.equal("不呼叫 diskutil eject", [call for call in diskutil_calls(environment) if call.startswith("eject")], [])


def dissent_reported(environment: Environment, checks: Checks) -> None:
    completed = environment.kobo("eject", diskutil=BUSY_DISKUTIL)
    checks.exit_code(completed, FAILED)
    for needle in ("dissented by PID 4242", "不會強制退出"):
        checks.contains("stderr", completed.stderr, needle, completed)
    checks.equal("只試一次一般退出", [call for call in diskutil_calls(environment) if call.startswith("eject")], [f"eject {volume_path(environment)}"])


def interrupted_write_needs_flag(environment: Environment, checks: Checks) -> None:
    (environment.fixture.volume / DATABASE_STAGING).write_bytes(b"")
    refused = environment.kobo("eject")
    checks.exit_code(refused, REFUSED)
    for needle in (DATABASE_STAGING, "--ignore-interrupted"):
        checks.contains("stderr", refused.stderr, needle, refused)
    checks.equal("拒絕時不呼叫 diskutil", diskutil_calls(environment), [])
    completed = environment.kobo("eject", "--ignore-interrupted")
    checks.exit_code(completed, OK)
    for needle in (DATABASE_STAGING, EJECTED):
        checks.contains("stdout", completed.stdout, needle, completed)
    checks.require("暫存檔留著", (environment.fixture.volume / DATABASE_STAGING).is_file(), completed.describe())


def not_a_kobo_refused(environment: Environment, checks: Checks) -> None:
    folder = environment.fixture.home / "不是Kobo"
    folder.mkdir()
    completed = environment.kobo("eject", volume=folder)
    checks.exit_code(completed, REFUSED)
    checks.contains("stderr", completed.stderr, "沒有 .kobo 資料夾", completed)
    checks.equal("不呼叫 diskutil", diskutil_calls(environment), [])


def other_leftovers_found(environment: Environment, checks: Checks) -> None:
    """設定檔與書封快取的暫存檔也要擋"""
    for relative in (CONF_STAGING, COVER_STAGING):
        path = environment.fixture.volume / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"")
    refused = environment.kobo("eject")
    checks.exit_code(refused, REFUSED)
    for needle in (CONF_STAGING, COVER_STAGING):
        checks.contains("stderr", refused.stderr, needle, refused)
    checks.equal("拒絕時不呼叫 diskutil", diskutil_calls(environment), [])


def missing_volume(environment: Environment, checks: Checks) -> None:
    completed = environment.kobo("eject", volume=environment.fixture.volume / "沒有這個")
    checks.exit_code(completed, FAILED)
    checks.contains("stderr", completed.stderr, "Kobo 沒有連線", completed)
    checks.equal("不呼叫 diskutil", diskutil_calls(environment), [])


EJECT_CASES: Final[Sequence[Case]] = (
    Case("eject 只查一次再一般退出，不改檔案", ejects),
    Case("異常：eject 內建磁碟拒絕", internal_disk_refused),
    Case("異常：eject 的 --volume 不是掛載點時拒絕", not_a_mount_point_refused),
    Case("異常：eject 被佔用時印出 diskutil 的原因、不強制", dissent_reported),
    Case("異常：eject 有中斷的暫存檔時要 --ignore-interrupted", interrupted_write_needs_flag),
    Case("異常：eject 找不到 Kobo", missing_volume),
    Case("異常：eject 的 --volume 不是 Kobo（沒有 .kobo）時拒絕", not_a_kobo_refused),
    Case("異常：eject 設定檔、書封快取的中斷暫存檔也要 --ignore-interrupted", other_leftovers_found),
)
