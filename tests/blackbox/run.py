"""黑箱驗證：只呼叫編譯出的 kobo 子命令，對合成的假 Kobo（tests/kobo-fixture）檢查輸出、資料庫與檔案。

    mise run blackbox                          編譯 release 版後跑全部案例
    mise run blackbox -- --update-golden       改寫 golden/（輸出有意改變時）
    mise run blackbox -- -k move               只跑名稱含 move 的案例（對不到任何案例時失敗）

mise run blackbox 帶 --strict：缺 opencc／kaf-cli 而略過的案例也算失敗。
已知缺口（cases.py 的 KnownGap）：實際失敗的斷言必須恰好是預期的那些；多了、少了或全過都算失敗。

每個案例在新的暫存目錄重建 fixture；--volume 指向假 Kobo、HOME 指向暫存目錄，
不碰 /Volumes/KOBOeReader 與真正的備份位置（四個 XDG_* 也指到暫存目錄）。
"""

import argparse
import sys
import tempfile
import traceback
from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path
from typing import Final

REPOSITORY: Final = Path(__file__).resolve().parents[2]
DEFAULT_BINARY: Final = REPOSITORY / "target" / "release" / "kobo"


class Status(StrEnum):
    PASSED = "通過"
    FAILED = "失敗"
    SKIPPED = "略過"
    KNOWN_GAP = "已知缺口"
    GAP_CLOSED = "缺口已補"


@dataclass(frozen=True, slots=True)
class Outcome:
    name: str
    status: Status
    details: tuple[str, ...]


class _Namespace(argparse.Namespace):
    binary: Path
    update_golden: bool
    keyword: str
    strict: bool


def judge_gap(case: "Case", gap: "KnownGap", failures: "list[Failure]") -> Outcome:
    """已知缺口：失敗的斷言要恰好是 gap.failing，否則算失敗（或缺口已補）"""
    labels = {failure.label for failure in failures}
    rendered = tuple(failure.render() for failure in failures)
    if not labels:
        return Outcome(case.name, Status.GAP_CLOSED, (gap.description,))
    unexpected = sorted(labels - set(gap.failing))
    passing = sorted(set(gap.failing) - labels)
    if not unexpected and not passing:
        return Outcome(case.name, Status.KNOWN_GAP, (gap.description, *rendered))
    summary = [f"非預期的失敗：{label}" for label in unexpected] + [f"預期失敗卻通過：{label}" for label in passing]
    return Outcome(case.name, Status.FAILED, (f"已知缺口跟預期不符（{gap.description}）", *summary, *rendered))


def run_case(case: "Case", binary: Path, update_golden: bool) -> Outcome:
    checks = Checks()
    with tempfile.TemporaryDirectory(prefix="kobo-blackbox-") as directory:
        try:
            environment = Environment(binary=binary, fixture=build(Path(directory)), update_golden=update_golden)
            case.run(environment, checks)
        except SkipCase as skip:
            return Outcome(case.name, Status.SKIPPED, (str(skip),))
        except Exception:
            # fixture 建壞或案例本身出錯：一律算失敗（即使是已知缺口），繼續跑其他案例
            return Outcome(case.name, Status.FAILED, (traceback.format_exc(),))
    if case.known_gap is not None:
        return judge_gap(case, case.known_gap, checks.failures)
    status = Status.FAILED if checks.failures else Status.PASSED
    return Outcome(case.name, status, tuple(failure.render() for failure in checks.failures))


def report(outcomes: list[Outcome], *, strict: bool) -> int:
    for outcome in outcomes:
        print(f"[{outcome.status}] {outcome.name}")
        if outcome.status is not Status.PASSED:
            for detail in outcome.details:
                print("    " + detail.replace("\n", "\n    "))
    counts = {status: sum(outcome.status is status for outcome in outcomes) for status in Status}
    print("\n" + "、".join(f"{status} {count}" for status, count in counts.items() if count))
    if counts[Status.GAP_CLOSED]:
        print("有已知缺口的案例通過了：把 cases.py 裡對應的 known_gap 拿掉。")
    if strict and counts[Status.SKIPPED]:
        print("--strict：有案例被略過（缺 opencc／kaf-cli？）也算失敗。")
    failed = counts[Status.FAILED] or counts[Status.GAP_CLOSED] or (strict and counts[Status.SKIPPED])
    return 1 if failed else 0


def main() -> int:
    parser = argparse.ArgumentParser(description="KoboManagement 的黑箱驗證")
    parser.add_argument("--binary", type=Path, default=DEFAULT_BINARY, help="要測的 kobo 執行檔")
    parser.add_argument("--update-golden", action="store_true", help="改寫 golden/ 的輸出")
    parser.add_argument("-k", dest="keyword", default="", help="只跑名稱含這個字串的案例")
    parser.add_argument("--strict", action="store_true", help="略過的案例也算失敗（mise run blackbox 預設帶）")
    arguments = parser.parse_args(namespace=_Namespace())
    if not arguments.binary.is_file():
        print(f"找不到 {arguments.binary}；請用 mise run blackbox（會先編譯）", file=sys.stderr)
        return 2
    every = (
        *CASES,
        *MANAGED_CASES,
        *BATCH_CASES,
        *META_CASES,
        *COVER_CASES,
        *BOOK_COVER_CASES,
        *NOTES_CASES,
        *SETTINGS_CASES,
        *EJECT_CASES,
        *PATHS_CASES,
    )
    selected = [case for case in every if arguments.keyword in case.name]
    if not selected:
        print(f"沒有名稱含「{arguments.keyword}」的案例", file=sys.stderr)
        return 2
    outcomes = [run_case(case, arguments.binary, arguments.update_golden) for case in selected]
    return report(outcomes, strict=arguments.strict)


if __name__ == "__main__":
    # 以 -I 執行時腳本目錄不在 sys.path；只在這裡加上同目錄與 fixture 產生器
    sys.path[:0] = [str(Path(__file__).resolve().parent), str(REPOSITORY / "tests" / "kobo-fixture")]
    from batch_cases import BATCH_CASES
    from book_cover_cases import BOOK_COVER_CASES
    from cases import CASES
    from cover_cases import COVER_CASES
    from eject_cases import EJECT_CASES
    from fixture import build
    from managed_cases import MANAGED_CASES
    from meta_cases import META_CASES
    from notes_cases import NOTES_CASES
    from paths_cases import PATHS_CASES
    from settings_cases import SETTINGS_CASES
    from harness import Case, Checks, Environment, Failure, KnownGap, SkipCase

    sys.exit(main())
