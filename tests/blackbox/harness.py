"""黑箱驗證的共用工具：執行編譯出的 kobo、拍下檔案快照、讀資料表與算差異、記錄檢查結果。"""

import difflib
import hashlib
import os
import re
import shutil
import sqlite3
import subprocess
import tempfile
from collections.abc import Callable, Collection, Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Final

from fixture import ENCODING, Fixture

GOLDEN_DIR: Final = Path(__file__).with_name("golden")
# 有已知缺口的 golden：golden/ 放正確的輸出，這裡放 app 目前的（錯誤）輸出，確保除了缺口以外沒有別的變化
CURRENT_OUTPUT_DIR: Final = GOLDEN_DIR / "known-gap"
# clean --apply 會呼叫 mdutil -i off <volume>：黑箱一律換成 PATH 上的這支假程式，不對真的系統工具下指令
FAKE_MDUTIL: Final = """#!/bin/sh
echo "Indexing disabled."
"""
# eject 會呼叫 diskutil info -plist／diskutil eject：同樣換成 PATH 上的假程式。每次呼叫的參數記在同目錄的 diskutil.log；
# 預設當成外接、可退出的磁碟（掛載點就是傳進來的路徑），退出成功
DISKUTIL_LOG: Final = "diskutil.log"
FAKE_DISKUTIL_TEMPLATE: Final = """#!/bin/sh
echo "$*" >> "$(dirname "$0")/diskutil.log"
case "$1" in
info) printf '<?xml version="1.0" encoding="UTF-8"?>\\n<plist version="1.0">\\n<dict>\\n'
      printf '\\t<key>Ejectable</key>\\n\\t<true/>\\n\\t<key>MountPoint</key>\\n\\t<string>%s</string>\\n' "$3"
      printf '\\t<key>RemovableMediaOrExternalDevice</key>\\n\\t<{external}/>\\n</dict>\\n</plist>\\n' ;;
eject) {eject} ;;
esac
"""
EJECT_SUCCEEDS: Final = 'echo "Disk $2 ejected"'
FAKE_DISKUTIL: Final = FAKE_DISKUTIL_TEMPLATE.format(external="true", eject=EJECT_SUCCEEDS)
DIRECTORY_MARK: Final = "<資料夾>"
PRESENT_MARK: Final = "<存在>"
COMMAND_TIMEOUT_SECONDS: Final = 60
DIFF_CONTEXT_LINES: Final = 2
DIFF_ROW_LIMIT: Final = 6
DESCRIBE_LIMIT: Final = 600
CAPACITY_LINE: Final = re.compile(r"^== 容量：.*$", re.MULTILINE)
BACKUP_STAMP: Final = re.compile(r"KoboReader-\d{8}-\d{6}(-\d+)?\.sqlite")
WAL_SUFFIX: Final = "-wal"
SHM_SUFFIX: Final = "-shm"
# 沒有主鍵或主鍵是亂數（Shelf.Id 是新建時的 UUID）的資料表，改用這些欄位辨認同一列
NATURAL_KEYS: Final[Mapping[str, tuple[str, ...]]] = {"Shelf": ("Name",)}

type Row = tuple[object, ...]
type Key = tuple[object, ...]


@dataclass(frozen=True, slots=True)
class Table:
    """一個資料表的欄位、辨認列用的欄位與所有列（排序後）"""

    columns: tuple[str, ...]
    key_columns: tuple[str, ...]
    rows: tuple[Row, ...]

    def keyed(self) -> dict[Key, Row]:
        indexes = [self.columns.index(column) for column in self.key_columns]
        return {tuple(row[index] for index in indexes) if indexes else row: row for row in self.rows}


type Tables = Mapping[str, Table]


@dataclass(frozen=True, slots=True, order=True)
class Change:
    """資料表的一筆變化：新增、刪除或某一欄改變（column 只在 changed 時有值）"""

    table: str
    kind: str
    key: Key
    column: str = ""


def added(table: str, *key: object) -> Change:
    return Change(table, "added", key)


def removed(table: str, *key: object) -> Change:
    return Change(table, "removed", key)


def changed(table: str, key: Key, *columns: str) -> list[Change]:
    return [Change(table, "changed", key, column) for column in columns]


@dataclass(frozen=True, slots=True)
class Snapshot:
    """假 Kobo 與 HOME 的狀態：每個檔案（含資料庫主檔與 -wal）的雜湊，加上每個資料表的每一列"""

    files: Mapping[str, str]
    tables: Tables


def volume_only(snapshot: Snapshot) -> Snapshot:
    """只留假 Kobo 的部分（不看 HOME 底下的備份）"""
    files = {key: value for key, value in snapshot.files.items() if key.startswith("volume/")}
    return Snapshot(files=files, tables=snapshot.tables)


def sidecar(path: Path, suffix: str) -> Path:
    return path.with_name(path.name + suffix)


def read_tables(database: Path) -> Tables:
    """所有資料表的所有列；讀的是含 -wal 的暫存複本，不在原處留下任何檔案"""
    with tempfile.TemporaryDirectory() as directory:
        copy = Path(directory) / database.name
        for suffix in ("", WAL_SUFFIX):
            if sidecar(database, suffix).exists():
                shutil.copy(sidecar(database, suffix), sidecar(copy, suffix))
        connection = sqlite3.connect(copy)
        try:
            names = [
                str(row[0])
                for row in connection.execute("select name from sqlite_master where type = 'table' order by name")
            ]
            tables: dict[str, Table] = {}
            for name in names:
                info = connection.execute(f'pragma table_info("{name}")').fetchall()
                columns = tuple(str(column[1]) for column in info)
                primary = tuple(
                    str(column[1]) for column in sorted(info, key=lambda column: int(column[5])) if column[5]
                )
                rows = tuple(sorted((tuple(row) for row in connection.execute(f'select * from "{name}"')), key=repr))
                tables[name] = Table(columns, NATURAL_KEYS.get(name, primary), rows)
            return tables
        finally:
            connection.close()


def table_changes(before: Tables, after: Tables, ignored: Collection[tuple[str, str]] = ()) -> list[Change]:
    """前後資料表的差異；ignored 是不比的（資料表, 欄位），例如每次寫入都會變的時間"""
    changes: list[Change] = []
    for name in sorted(before.keys() | after.keys()):
        old = before[name].keyed() if name in before else {}
        new = after[name].keyed() if name in after else {}
        columns = (before.get(name) or after[name]).columns
        changes += [Change(name, "added", key) for key in new.keys() - old.keys()]
        changes += [Change(name, "removed", key) for key in old.keys() - new.keys()]
        for key in old.keys() & new.keys():
            changes += [
                Change(name, "changed", key, column)
                for column, old_value, new_value in zip(columns, old[key], new[key], strict=True)
                if old_value != new_value and (name, column) not in ignored
            ]
    return sorted(changes, key=repr)


def file_digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


@dataclass(frozen=True, slots=True)
class Completed:
    """kobo 執行一次的結果"""

    arguments: tuple[str, ...]
    exit_code: int
    stdout: str
    stderr: str

    def describe(self) -> str:
        return (
            f"$ kobo {' '.join(self.arguments)}\n  exit {self.exit_code}\n"
            f"  stdout: {self.stdout.strip()[:DESCRIBE_LIMIT]!r}\n  stderr: {self.stderr.strip()[:DESCRIBE_LIMIT]!r}"
        )


class SkipCase(Exception):  # noqa: N818 -- 不是錯誤，是「略過」的訊號
    """環境缺少條件（例如沒裝 opencc），這個案例略過"""


@dataclass(frozen=True, slots=True)
class Failure:
    """沒過的斷言：label 固定（已知缺口用它比對），detail 是這次的實際內容"""

    label: str
    detail: str

    def render(self) -> str:
        return f"{self.label}\n{self.detail}".rstrip()


@dataclass(slots=True)
class Checks:
    """一個案例裡的所有斷言；失敗不中斷，全部記下來"""

    failures: list[Failure] = field(default_factory=list[Failure])

    def require(self, label: str, condition: bool, detail: str = "") -> bool:
        if not condition:
            self.failures.append(Failure(label, detail))
        return condition

    def equal(self, label: str, actual: object, expected: object) -> bool:
        return self.require(label, actual == expected, f"  實際：{actual!r}\n  預期：{expected!r}")

    def exit_code(self, completed: Completed, expected: int) -> bool:
        return self.require(f"exit code 應為 {expected}", completed.exit_code == expected, completed.describe())

    def contains(self, label: str, text: str, needle: str, completed: Completed) -> bool:
        return self.require(f"{label}應包含「{needle}」", needle in text, completed.describe())

    def unchanged(self, label: str, before: Snapshot, after: Snapshot) -> bool:
        return self.require(f"{label}：檔案與資料表都應不變", before == after, snapshot_diff(before, after))

    def changes(
        self, before: Tables, after: Tables, expected: Sequence[Change], ignored: Collection[tuple[str, str]] = ()
    ) -> bool:
        actual = table_changes(before, after, ignored)
        wanted = sorted(set(expected), key=repr)
        unexpected = [change for change in actual if change not in wanted]
        missing = [change for change in wanted if change not in actual]
        detail = "\n".join([f"  多出：{change}" for change in unexpected] + [f"  缺少：{change}" for change in missing])
        return self.require("資料表的變化應恰好是預期清單", not unexpected and not missing, detail)


@dataclass(frozen=True, slots=True)
class Environment:
    """一個案例可用的東西：乾淨的 fixture 與執行 kobo 的方式"""

    binary: Path
    fixture: Fixture
    update_golden: bool

    def kobo(
        self,
        *arguments: str,
        volume: Path | None = None,
        extra_environment: Mapping[str, str] | None = None,
        mdutil: str = FAKE_MDUTIL,
        diskutil: str = FAKE_DISKUTIL,
    ) -> Completed:
        """執行子命令；一律帶 --volume（預設指向假 Kobo）、HOME 與四個 XDG_* 指向暫存目錄，
        PATH 最前面放假的 mdutil、diskutil（腳本內容是 mdutil、diskutil）"""
        target = self.fixture.volume if volume is None else volume
        full = (*arguments, "--volume", str(target))
        fake_bin = self.fixture.home.parent / "fake-bin"
        fake_bin.mkdir(exist_ok=True)
        fake_mdutil = fake_bin / "mdutil"
        fake_mdutil.write_text(mdutil, encoding=ENCODING)
        fake_mdutil.chmod(0o755)
        fake_diskutil = fake_bin / "diskutil"
        fake_diskutil.write_text(diskutil, encoding=ENCODING)
        fake_diskutil.chmod(0o755)
        # 時間一律以本地時區顯示：固定成 UTC，輸出才跟執行的電腦無關
        environment = {
            **os.environ, **self.fixture.xdg, **(extra_environment or {}), "HOME": str(self.fixture.home), "TZ": "UTC"
        }
        environment["PATH"] = f"{fake_bin}{os.pathsep}{environment.get('PATH', '')}"
        process = subprocess.run(
            [str(self.binary), *full],
            capture_output=True,
            env=environment,
            timeout=COMMAND_TIMEOUT_SECONDS,
            check=False,
        )
        return Completed(
            arguments=full,
            exit_code=process.returncode,
            stdout=process.stdout.decode(ENCODING, errors="replace"),
            stderr=process.stderr.decode(ENCODING, errors="replace"),
        )

    def snapshot(self) -> Snapshot:
        """假 Kobo 與 HOME 底下每個路徑 → 內容的 sha256（資料夾記為 <資料夾>、-shm 是共享記憶體只記存在）。

        每次讀取都會存的裝置快照（fixture.snapshots 與建立它時一起建的上層資料夾）不算，由快照的案例另外檢查。
        """
        files: dict[str, str] = {}
        shm = sidecar(self.fixture.database, SHM_SUFFIX)
        snapshots = self.fixture.snapshots
        for label, root in (("volume", self.fixture.volume), ("home", self.fixture.home)):
            for path in sorted(root.rglob("*")):
                if path.is_relative_to(snapshots) or (path.is_dir() and snapshots.is_relative_to(path)):
                    continue
                key = f"{label}/{path.relative_to(root).as_posix()}"
                if path.is_dir():
                    files[key] = DIRECTORY_MARK
                elif path == shm:
                    files[key] = PRESENT_MARK
                else:
                    files[key] = file_digest(path)
        return Snapshot(files=files, tables=read_tables(self.fixture.database))

    def tables(self) -> Tables:
        return read_tables(self.fixture.database)

    def query(self, sql: str, parameters: Sequence[object] = ()) -> list[Row]:
        """讀資料庫的暫存複本（含 -wal），不在假 Kobo 上留下任何檔案"""
        with tempfile.TemporaryDirectory() as directory:
            copy = Path(directory) / self.fixture.database.name
            for suffix in ("", WAL_SUFFIX):
                if sidecar(self.fixture.database, suffix).exists():
                    shutil.copy(sidecar(self.fixture.database, suffix), sidecar(copy, suffix))
            connection = sqlite3.connect(copy)
            try:
                return [tuple(row) for row in connection.execute(sql, tuple(parameters)).fetchall()]
            finally:
                connection.close()

    def backups(self) -> list[Path]:
        """備份的主檔（一份備份＝主檔加上當時存在的 -wal／-shm）"""
        return [path for path in self.backup_files() if path.name.endswith(".sqlite")]

    def backup_files(self) -> list[Path]:
        directory = self.fixture.backups
        return sorted(directory.iterdir()) if directory.is_dir() else []

    def normalize(self, text: str) -> str:
        """把本機會變的部分（暫存路徑、容量、備份時間）換成固定字樣，才能跟 golden 比"""
        text = text.replace(str(self.fixture.volume), "<VOLUME>").replace(str(self.fixture.home), "<HOME>")
        text = CAPACITY_LINE.sub("== 容量：<依磁碟而定>", text)
        return BACKUP_STAMP.sub("KoboReader-<時間>.sqlite", text)

    def golden(self, checks: Checks, name: str, completed: Completed, *, known_gap: bool) -> None:
        """輸出跟 golden/<name>.txt（正確的輸出）比。

        known_gap 時 app 目前的輸出還不對：另外跟 golden/known-gap/<name>.txt（目前的輸出）比，這個要相同；
        --update-golden 只改寫「目前的輸出」那一份，正確的 golden 一律手寫。
        """
        actual = self.normalize(completed.stdout)
        current = CURRENT_OUTPUT_DIR / f"{name}.txt"
        if self.update_golden:
            target = current if known_gap else GOLDEN_DIR / f"{name}.txt"
            target.write_text(actual, encoding=ENCODING)
        compare_text(checks, GOLDEN_DIR / f"{name}.txt", actual)
        if known_gap:
            compare_text(checks, current, actual)


def compare_text(checks: Checks, path: Path, actual: str) -> None:
    label = f"輸出應等於 {path.relative_to(GOLDEN_DIR.parent).as_posix()}"
    if not path.exists():
        checks.require(label, False, "  檔案不存在")
        return
    expected = path.read_text(encoding=ENCODING)
    diff = difflib.unified_diff(
        expected.splitlines(),
        actual.splitlines(),
        fromfile=path.name,
        tofile="實際輸出",
        lineterm="",
        n=DIFF_CONTEXT_LINES,
    )
    checks.require(label, actual == expected, "\n".join(diff))


def table_diff(name: str, before: Table, after: Table) -> list[str]:
    removed_rows = [row for row in before.rows if row not in after.rows]
    added_rows = [row for row in after.rows if row not in before.rows]
    lines = [f"  * 資料表 {name}：少了 {len(removed_rows)} 列、多了 {len(added_rows)} 列"]
    lines += [f"      - {row!r}" for row in removed_rows[:DIFF_ROW_LIMIT]]
    lines += [f"      + {row!r}" for row in added_rows[:DIFF_ROW_LIMIT]]
    return lines


def snapshot_diff(before: Snapshot, after: Snapshot) -> str:
    old, new = before.files, after.files
    lines = [f"  - 消失：{key}" for key in sorted(old.keys() - new.keys())]
    lines += [f"  + 新增：{key}" for key in sorted(new.keys() - old.keys())]
    lines += [f"  * 改變：{key}" for key in sorted(old.keys() & new.keys()) if old[key] != new[key]]
    empty = Table((), (), ())
    for name in sorted(before.tables.keys() | after.tables.keys()):
        old_table, new_table = before.tables.get(name, empty), after.tables.get(name, empty)
        if old_table != new_table:
            lines += table_diff(name, old_table, new_table)
    return "\n".join(lines)


@dataclass(frozen=True, slots=True)
class KnownGap:
    """app 還沒做到的行為：failing 是目前「應該」失敗的斷言 label，實際失敗的必須恰好是這些"""

    description: str
    failing: tuple[str, ...]


@dataclass(frozen=True, slots=True)
class Case:
    """一個案例：名稱、執行函式，以及（有的話）已知缺口"""

    name: str
    run: Callable[[Environment, Checks], None]
    known_gap: KnownGap | None = None
