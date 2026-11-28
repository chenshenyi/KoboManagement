"""黑箱案例：檔案位置改成 XDG（kobo paths）、第一次執行時從舊位置複製過來，以及讀取時存的裝置快照與 diff。

四個 XDG_* 都指到 HOME 底下的暫存資料夾。舊位置（HOME 的 kobo-backup-db/、Library/Application Support/KoboManagement/ui.json）
有檔案時，第一次執行任何子命令就複製到新位置並比對內容、舊的保留、stderr 說明一次；之後不再說明。

裝置快照（<XDG_DATA_HOME>/kobo-management/snapshots，一次連線一份）：讀取前後 Kobo 逐位元組不變、只含資料庫與設定檔；
diff 以上次接上為基準，同一次連線內工具自己寫入不換基準；保留份數以連線為單位；存不了只警告、清掉 .partial-*。
"""

import os
import shutil
import sqlite3
import stat
from collections.abc import Sequence
from pathlib import Path
from typing import Final

import fixture as fx
from cases import OK, REFUSED
from harness import Case, Checks, Environment, file_digest

LEGACY_FILES: Final = {
    "kobo-backup-db/KoboReader-20261125-120000.sqlite": b"database backup",
    "kobo-backup-db/conf/Kobo eReader-20261125-120000.conf": b"conf backup",
    "kobo-backup-db/covers/0123456789abcdef/book.txt": b"ContentID=x\n",
    "Library/Application Support/KoboManagement/ui.json": b'{"sidebar":{}}',
}
MIGRATED: Final = {
    "kobo-backup-db/KoboReader-20261125-120000.sqlite": "xdg-data/kobo-management/backups/db/KoboReader-20261125-120000.sqlite",
    "kobo-backup-db/conf/Kobo eReader-20261125-120000.conf": "xdg-data/kobo-management/backups/conf/Kobo eReader-20261125-120000.conf",
    "kobo-backup-db/covers/0123456789abcdef/book.txt": "xdg-data/kobo-management/backups/covers/0123456789abcdef/book.txt",
    "Library/Application Support/KoboManagement/ui.json": "xdg-config/kobo-management/ui.json",
}


def migrates_once_and_keeps_old(environment: Environment, checks: Checks) -> None:
    home = environment.fixture.home
    for relative, content in LEGACY_FILES.items():
        path = home / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)
    first = environment.kobo("shelves")
    checks.exit_code(first, OK)
    checks.contains("stderr", first.stderr, "複製到新位置並比對過內容", first)
    checks.contains("stderr", first.stderr, "~/kobo-backup-db/ → ~/xdg-data/kobo-management/backups/", first)
    for old, new in MIGRATED.items():
        target = home / new
        checks.require(f"已複製 {new}", target.is_file(), first.describe())
        if target.is_file():
            checks.equal(f"{new} 內容相同", file_digest(target), file_digest(home / old))
            checks.equal(f"{new} 權限 0600", target.stat().st_mode & 0o777, 0o600)
        checks.require(f"舊的 {old} 保留", (home / old).is_file(), first.describe())
    second = environment.kobo("shelves")
    checks.exit_code(second, OK)
    checks.equal("第二次不再說明", second.stderr, "")
    checks.equal("stdout 不受影響", second.stdout, first.stdout)


def nothing_to_migrate_is_silent(environment: Environment, checks: Checks) -> None:
    completed = environment.kobo("shelves")
    checks.exit_code(completed, OK)
    checks.equal("沒有舊檔時不說明", completed.stderr, "")
    state = environment.fixture.home / "xdg-state"
    checks.require("沒有舊檔時不寫紀錄", not any(Path(state).rglob("*")) if state.exists() else True, completed.describe())


def paths_lists_locations(environment: Environment, checks: Checks) -> None:
    """kobo paths：四種位置都標出來自哪個 XDG_*、備份的子資料夾、舊位置；不寫任何檔案"""
    before = environment.snapshot()
    completed = environment.kobo("paths")
    checks.exit_code(completed, OK)
    checks.equal("stderr 應為空", completed.stderr, "")
    for needle in (
        f"Kobo  {environment.fixture.volume}（--volume）",
        "設定  ~/xdg-config/kobo-management/（XDG_CONFIG_HOME）",
        "  視窗設定：~/xdg-config/kobo-management/ui.json",
        "資料  ~/xdg-data/kobo-management/（XDG_DATA_HOME）",
        "  備份（資料庫）：~/xdg-data/kobo-management/backups/db/",
        "  備份（Kobo eReader.conf）：~/xdg-data/kobo-management/backups/conf/",
        "  備份（原封面快取）：~/xdg-data/kobo-management/backups/covers/",
        "  備份（原書檔）：~/xdg-data/kobo-management/backups/books/",
        "狀態  ~/xdg-state/kobo-management/（XDG_STATE_HOME）",
        "快取  ~/xdg-cache/kobo-management/（XDG_CACHE_HOME）",
        "  裝置快照（資料庫與設定檔，每台 Kobo 一個資料夾、一次連線一份）：~/xdg-data/kobo-management/snapshots/",
        "移出 Kobo 的字型與圖片：~/kobo-removed/",
        "舊位置 ~/kobo-backup-db：不存在",
    ):
        checks.contains("stdout", completed.stdout, needle, completed)
    checks.unchanged("kobo paths", before, environment.snapshot())


def failed_migration_blocks_backups(environment: Environment, checks: Checks) -> None:
    """遷移失敗（舊資料夾有讀不了的子資料夾）：會建立備份的寫入拒絕（結束碼 3）、新位置沒多出備份；唯讀照常"""
    home = environment.fixture.home
    locked = home / "kobo-backup-db" / "books"
    (locked / "0123").mkdir(parents=True)
    (locked / "0123" / "original.epub").write_bytes(b"epub")
    (home / "kobo-backup-db" / "KoboReader-20261125-120000.sqlite").write_bytes(b"database backup")
    locked.chmod(0o000)
    try:
        before = environment.snapshot()
        refused = environment.kobo("rename", "測試手冊", "新標題", "--apply")
        checks.exit_code(refused, REFUSED)
        checks.contains("stderr", refused.stderr, "從舊位置複製檔案失敗", refused)
        checks.contains("stderr", refused.stderr, "拒絕寫入", refused)
        checks.contains("stderr", refused.stderr, "kobo -- paths", refused)
        checks.equal("新位置沒有多出備份", environment.backups(), [])
        checks.require("資料庫不變", before.tables == environment.snapshot().tables, refused.describe())
        settings = environment.kobo("settings", "set", "AutoOffMinutes=30", "--apply")
        checks.exit_code(settings, REFUSED)
        read_only = environment.kobo("books")
        checks.exit_code(read_only, OK)
    finally:
        locked.chmod(0o700)
    retried = environment.kobo("rename", "測試手冊", "新標題", "--apply")
    checks.exit_code(retried, OK)
    checks.contains("修好後重新複製：stderr", retried.stderr, "複製到新位置並比對過內容", retried)
    checks.require("舊的資料庫備份複製過來了", (environment.fixture.backups / "KoboReader-20261125-120000.sqlite").is_file(), retried.describe())


# ── 裝置快照與 diff ───────────────────────────────────────────

MANUAL: Final = fx.sideloaded(fx.RENAMEABLE_PDF)
SNAPSHOT_FILES: Final = [".kobo/Kobo/Kobo eReader.conf", ".kobo/KoboReader.sqlite"]
NO_PREVIOUS: Final = "還沒有上次接上時的快照可以比較"
WARNING: Final = "這次沒有存到裝置快照"


def connections(environment: Environment, folder: Path | None = None) -> list[Path]:
    """這台的快照資料夾（一次連線一份），由舊到新；名稱是時間，排序就是新舊"""
    folder = environment.fixture.device_snapshots if folder is None else folder
    if not folder.is_dir():
        return []
    return sorted(path for path in folder.iterdir() if path.is_dir() and not path.name.startswith("."))


def volume_state(root: Path) -> dict[str, tuple[str, int, int]]:
    """假 Kobo 每個檔案的雜湊、大小、修改時間（ns）；資料夾只記存在"""
    state: dict[str, tuple[str, int, int]] = {}
    for path in sorted(root.rglob("*")):
        key = path.relative_to(root).as_posix()
        if path.is_dir():
            state[key] = ("<資料夾>", 0, 0)
        else:
            info = path.stat()
            state[key] = (file_digest(path), info.st_size, info.st_mtime_ns)
    return state


def use_kobo(environment: Environment, sql: str, parameters: tuple[object, ...] = ()) -> None:
    """模擬拔掉 USB 在 Kobo 上用過再接上：資料庫在工具以外被改過"""
    connection = sqlite3.connect(environment.fixture.database)
    try:
        connection.execute(sql, parameters)
        connection.commit()
        connection.execute("pragma wal_checkpoint(TRUNCATE)")
    finally:
        connection.close()


def finish_manual(environment: Environment) -> None:
    use_kobo(environment, "update content set ReadStatus = 2, ___PercentRead = 100 where ContentID = ?", (MANUAL,))


def snapshot_reads_are_read_only(environment: Environment, checks: Checks) -> None:
    """每個會讀 Kobo 的子命令前後，假 Kobo 每個檔案的內容、大小、修改時間都不變；快照只含資料庫與設定檔（不含 device.salt.conf）、
    逐位元組等於 Kobo 上的，資料夾只有本人能讀寫；內容沒變時不另存"""
    volume = environment.fixture.volume
    for arguments in (("report",), ("books",), ("shelves",), ("diff",), ("notes",), ("shelve",), ("delete-words", "航標")):
        before = volume_state(volume)
        completed = environment.kobo(*arguments)
        checks.exit_code(completed, OK)
        checks.equal(f"kobo {arguments[0]}：Kobo 逐位元組不變", volume_state(volume), before)
    folders = connections(environment)
    if not checks.equal("內容沒變：一次連線一份", len(folders), 1):
        return
    snapshot = folders[0]
    copied = sorted(path.relative_to(snapshot).as_posix() for path in snapshot.rglob("*") if path.is_file() and path.parent != snapshot)
    checks.equal("快照只含資料庫與設定檔", copied, SNAPSHOT_FILES)
    modes = {path.name: oct(stat.S_IMODE(path.stat().st_mode)) for path in snapshot.rglob("*") if path.is_file()}
    checks.equal("快照裡的檔案（含 identity、own-writes）只有本人能讀寫", set(modes.values()), {oct(0o600)})
    for relative in copied:
        checks.equal(f"{relative} 等於 Kobo 上的", file_digest(snapshot / relative), file_digest(volume / relative))
    mode = stat.S_IMODE(os.stat(environment.fixture.device_snapshots).st_mode)
    checks.equal("快照資料夾只有本人能讀寫", oct(mode), oct(0o700))


def diff_since_last_connection(environment: Environment, checks: Checks) -> None:
    """第一次接上沒有基準；Kobo 用過再接上，diff 列出這段期間的變化，同一次連線再跑結果相同"""
    first = environment.kobo("diff")
    checks.exit_code(first, OK)
    checks.contains("stdout", first.stdout, NO_PREVIOUS, first)
    finish_manual(environment)
    use_kobo(environment, "update ShelfContent set _IsDeleted = 'true' where ShelfName = '旅行' and ContentId like '%雲端講義%'")
    second = environment.kobo("diff")
    checks.exit_code(second, OK)
    for needle in ("跟上次接上（", "閱讀進度（1）", "測試手冊.pdf：", "→ 已讀完 100%", "- 「旅行」移出 雲端講義.pdf"):
        checks.contains("stdout", second.stdout, needle, second)
    again = environment.kobo("diff")
    checks.equal("同一次連線再跑一次結果相同", again.stdout, second.stdout)
    checks.equal("兩次連線各一份", len(connections(environment)), 2)


def own_writes_keep_baseline(environment: Environment, checks: Checks) -> None:
    """同一次連線內工具自己寫入（move --apply 兩次）後重讀：基準還是上次接上，Kobo 上的變化與工具的寫入都列出；連線數不變"""
    environment.kobo("shelves")
    finish_manual(environment)
    environment.kobo("shelves")
    before = [path.name for path in connections(environment)]
    for shelf in ("旅行", "小說"):
        completed = environment.kobo("move", "星河旅人", "--to", shelf, "--keep", "--apply")
        checks.exit_code(completed, OK)
    diff = environment.kobo("diff")
    checks.exit_code(diff, OK)
    for needle in ("測試手冊.pdf：", "→ 已讀完 100%", "+ 「旅行」加入 星河旅人.kepub.epub"):
        checks.contains("寫入後基準不變：上次接上之後的變化都在", diff.stdout, needle, diff)
    checks.equal("同一次連線的寫入不新增快照", [path.name for path in connections(environment)], before)


def rotation_by_connection(environment: Environment, checks: Checks) -> None:
    """KOBO_SNAPSHOTS_KEPT=2：第三次連線刪掉最舊的；同一次連線寫入再多次也不會把上次連線輪掉"""
    kept = {"KOBO_SNAPSHOTS_KEPT": "2"}
    names: list[str] = []
    for percent in (10, 20, 30):
        use_kobo(environment, "update content set ___PercentRead = ? where ContentID = ?", (percent, MANUAL))
        checks.exit_code(environment.kobo("shelves", extra_environment=kept), OK)
        names.extend(path.name for path in connections(environment) if path.name not in names)
    current = [path.name for path in connections(environment)]
    checks.equal("只留最近兩次連線", current, names[1:])
    for shelf in ("旅行", "小說", "新櫃"):
        completed = environment.kobo("move", "星河旅人", "--to", shelf, "--keep", "--apply", extra_environment=kept)
        checks.exit_code(completed, OK)
    checks.equal("寫入三次後上次連線那份還在", [path.name for path in connections(environment)], current)


def snapshot_failure_only_warns(environment: Environment, checks: Checks) -> None:
    """存不了快照（保留份數設錯）只在 stderr 警告，讀取照常；diff 不比較；中斷留下的 .partial-* 下次存快照時清掉"""
    bad = {"KOBO_SNAPSHOTS_KEPT": "0"}
    expected = environment.kobo("shelves")
    completed = environment.kobo("shelves", extra_environment=bad)
    checks.exit_code(completed, OK)
    checks.contains("stderr", completed.stderr, WARNING, completed)
    checks.equal("讀取照常", completed.stdout, expected.stdout)
    diff = environment.kobo("diff", extra_environment=bad)
    checks.exit_code(diff, OK)
    checks.equal("沒存到快照時 diff 不比較", diff.stdout, "")
    leftover = environment.fixture.device_snapshots / ".partial-interrupted" / ".kobo"
    leftover.mkdir(parents=True)
    checks.exit_code(environment.kobo("shelves"), OK)
    checks.require("中斷留下的暫存資料夾已清掉", not leftover.parent.exists())


def cleaning_empty_wal_keeps_baseline(environment: Environment, checks: Checks) -> None:
    """Kobo 用過再接上、留著空的 -wal；clean --apply 刪掉它（不經 write_database）不算新的一次連線，基準不變"""
    environment.kobo("shelves")
    finish_manual(environment)
    # Kobo 退出 USB 時常留下空的 -wal（FAT 上刪不掉）
    wal = Path(f"{environment.fixture.database}-wal")
    wal.write_bytes(b"")
    checks.exit_code(environment.kobo("shelves"), OK)
    before = [path.name for path in connections(environment)]
    checks.exit_code(environment.kobo("clean", "--apply"), OK)
    checks.require("clean 刪掉了空的 -wal", not wal.exists())
    diff = environment.kobo("diff")
    checks.exit_code(diff, OK)
    checks.contains("清掉空 -wal 後基準不變", diff.stdout, "→ 已讀完 100%", diff)
    checks.equal("清掉空 -wal 不新增快照", [path.name for path in connections(environment)], before)


OTHER_SERIAL: Final = "N0000FAKE00001"
OTHER_VERSION: Final = f"{OTHER_SERIAL},4.1.15,4.38.23038,4.1.15,4.1.15,00000000-0000-0000-0000-000000000383\n"


def snapshots_per_device(environment: Environment, checks: Checks) -> None:
    """另一台 Kobo（不同序號）的快照放在自己的資料夾：只跟同一台比較，KOBO_SNAPSHOTS_KEPT=1 輪替也不會輪掉這台的"""
    kept = {"KOBO_SNAPSHOTS_KEPT": "1"}
    checks.exit_code(environment.kobo("shelves", extra_environment=kept), OK)
    mine = [path.name for path in connections(environment)]
    other = environment.fixture.volume.parent / "另一台" / environment.fixture.volume.name
    shutil.copytree(environment.fixture.volume, other)
    (other / ".kobo" / "version").write_text(OTHER_VERSION, encoding=fx.ENCODING)
    other_folder = environment.fixture.snapshots / OTHER_SERIAL
    first = environment.kobo("diff", volume=other, extra_environment=kept)
    checks.contains("另一台第一次接上：沒有基準（不跟這台比）", first.stdout, NO_PREVIOUS, first)
    for percent in (40, 50):
        connection = sqlite3.connect(other / ".kobo" / "KoboReader.sqlite")
        try:
            connection.execute("update content set ___PercentRead = ? where ContentID = ?", (percent, MANUAL))
            connection.commit()
        finally:
            connection.close()
        checks.exit_code(environment.kobo("shelves", volume=other, extra_environment=kept), OK)
    checks.equal("另一台只留一次連線", len(connections(environment, other_folder)), 1)
    checks.equal("這台的快照不被另一台輪掉", [path.name for path in connections(environment)], mine)
    diff = environment.kobo("diff", extra_environment=kept)
    checks.contains("這台照樣跟自己上次接上比較", diff.stdout, NO_PREVIOUS, diff)


SNAPSHOT_CASES: Final[Sequence[Case]] = (
    Case("裝置快照：讀取前後 Kobo 逐位元組不變、只含資料庫與設定檔、只有本人能讀", snapshot_reads_are_read_only),
    Case("diff：以上次接上為基準，同一次連線再跑結果相同", diff_since_last_connection),
    Case("diff：同一次連線內工具自己寫入不換基準", own_writes_keep_baseline),
    Case("裝置快照：保留份數以連線為單位", rotation_by_connection),
    Case("異常：存不了裝置快照只警告、清掉 .partial-*", snapshot_failure_only_warns),
    Case("diff：clean 清掉空的 -wal 後基準不變", cleaning_empty_wal_keeps_baseline),
    Case("裝置快照：每台 Kobo 分開比較與輪替", snapshots_per_device),
)


PATHS_CASES: Final[Sequence[Case]] = (
    Case("kobo paths 列出四種位置、備份子資料夾與舊位置，不寫檔", paths_lists_locations),
    Case("第一次執行從舊位置複製到 XDG：比對內容、舊的保留、只說明一次", migrates_once_and_keeps_old),
    Case("沒有舊檔時不說明、不寫紀錄", nothing_to_migrate_is_silent),
    Case("異常：遷移失敗時拒絕會建立備份的寫入、唯讀照常，修好後重試", failed_migration_blocks_backups),
    *SNAPSHOT_CASES,
)
