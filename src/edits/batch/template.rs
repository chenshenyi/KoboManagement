//! 批次改標題的命名樣板，例如 `春演-{#} {title}`、`{#}. {title}`、`{title} ({#})`。
//!
//! 佔位符：`{#}` 編號（自動位數）、`{#:n}` 指定 n 位（1–9）、`{title}` 目前標題（還原同一樣板之後）、
//! `{file}` 檔名去掉副檔名（`.kepub.epub` 整段去掉）；字面的大括號寫 `{{`、`}}`。
//! 套用前先「還原」：目前標題已經符合同一樣板時取出原本的 `{title}` 再套，所以重跑結果相同、換順序會重新編號。

use std::mem;

/// 自動位數至少兩位（`01`），最大編號更長時跟著加長
const MIN_AUTO_WIDTH: usize = 2;
const PLACEHOLDER_HELP: &str = "可用 {#}、{#:n}（n 為 1–9）、{title}、{file}，字面的大括號寫 {{ 與 }}";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Literal(String),
    /// 指定位數（`{#:n}`）；`None` 是自動位數
    Number(Option<usize>),
    Title,
    File,
}

impl Piece {
    const fn name(&self) -> &'static str {
        match self {
            Self::Literal(_) => "",
            Self::Number(_) => "{#}",
            Self::Title => "{title}",
            Self::File => "{file}",
        }
    }

    const fn is_text(&self) -> bool {
        matches!(self, Self::Title | Self::File)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pieces: Vec<Piece>,
}

/// 目前標題符合樣板時還原出的原標題與被拿掉的舊編號
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    pub title: String,
    pub number: Option<String>,
}

/// 位置以「第幾個字」（從 1 起算的字元位置）表示，方便對照輸入
fn parse_pieces(text: &str) -> Result<Vec<(usize, Piece)>, String> {
    let characters: Vec<char> = text.chars().collect();
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut index = 0;
    while let Some(&character) = characters.get(index) {
        let position = index + 1;
        let next = characters.get(index + 1).copied();
        match (character, next) {
            ('{', Some('{')) | ('}', Some('}')) => {
                literal.push(character);
                index += 2;
            }
            ('{', _) => {
                let rest = characters.get(index + 1..).unwrap_or_default();
                let Some(length) = rest.iter().position(|&candidate| candidate == '}') else {
                    return Err(format!("樣板第 {position} 個字的「{{」沒有對應的「}}」（{PLACEHOLDER_HELP}）"));
                };
                let name: String = rest.iter().take(length).collect();
                let piece = placeholder(&name).ok_or_else(|| {
                    format!("樣板第 {position} 個字的「{{{name}}}」不是認得的佔位符（{PLACEHOLDER_HELP}）")
                })?;
                if !literal.is_empty() {
                    pieces.push((position, Piece::Literal(mem::take(&mut literal))));
                }
                pieces.push((position, piece));
                index += length + 2;
            }
            ('}', _) => return Err(format!("樣板第 {position} 個字的「}}」落單（{PLACEHOLDER_HELP}）")),
            _ if character.is_control() => return Err(format!("樣板第 {position} 個字是控制字元，不能放進標題")),
            _ => {
                literal.push(character);
                index += 1;
            }
        }
    }
    if !literal.is_empty() {
        pieces.push((characters.len(), Piece::Literal(literal)));
    }
    Ok(pieces)
}

fn placeholder(name: &str) -> Option<Piece> {
    match name {
        "#" => Some(Piece::Number(None)),
        "title" => Some(Piece::Title),
        "file" => Some(Piece::File),
        _ => {
            let mut digits = name.strip_prefix("#:")?.chars();
            match (digits.next().and_then(|digit| digit.to_digit(10)), digits.next()) {
                (Some(width @ 1..=9), None) => usize::try_from(width).ok().map(|size| Piece::Number(Some(size))),
                _ => None,
            }
        }
    }
}

/// `{#}`、`{title}`、`{file}` 各最多一次，`{#}` 跟 `{title}`／`{file}` 之間至少隔一個字面字元
fn check_structure(pieces: &[(usize, Piece)]) -> Result<(), String> {
    for (index, (position, piece)) in pieces.iter().enumerate() {
        let repeated = pieces.iter().take(index).any(|(_, earlier)| {
            mem::discriminant(earlier) == mem::discriminant(piece) && !matches!(piece, Piece::Literal(_))
        });
        if repeated {
            return Err(format!("樣板第 {position} 個字的 {} 重複了，每種佔位符只能用一次", piece.name()));
        }
    }
    for pair in pieces.windows(2) {
        if let [(_, first), (position, second)] = pair {
            let touching = matches!(first, Piece::Number(_)) && second.is_text()
                || first.is_text() && matches!(second, Piece::Number(_));
            if touching {
                return Err(format!(
                    "樣板第 {position} 個字：{} 跟 {} 之間至少要有一個字（例如空白），否則分不出編號跟標題",
                    first.name(),
                    second.name()
                ));
            }
        }
    }
    if pieces.iter().all(|(_, piece)| matches!(piece, Piece::Literal(_))) {
        return Err("樣板至少要有 {#}、{title} 或 {file} 其中之一".to_owned());
    }
    Ok(())
}

/// 樣板開頭與結尾的空白不算（標題不留前後空白）
fn trim_ends(pieces: &mut Vec<Piece>) {
    if let Some(Piece::Literal(first)) = pieces.first_mut() {
        *first = first.trim_start().to_owned();
    }
    if let Some(Piece::Literal(last)) = pieces.last_mut() {
        *last = last.trim_end().to_owned();
    }
    pieces.retain(|piece| !matches!(piece, Piece::Literal(text) if text.is_empty()));
}

impl Template {
    /// 解析樣板；語法錯誤時回傳指出位置的原因
    pub fn parse(text: &str) -> Result<Self, String> {
        let located = parse_pieces(text)?;
        check_structure(&located)?;
        let mut pieces: Vec<Piece> = located.into_iter().map(|(_, piece)| piece).collect();
        trim_ends(&mut pieces);
        Ok(Self { pieces })
    }

    pub fn has_number(&self) -> bool {
        self.pieces.iter().any(|piece| matches!(piece, Piece::Number(_)))
    }

    /// 編號的位數：`{#:n}` 是 n（放不下最大編號時回傳錯誤），`{#}` 是 max(2, 最大編號的位數)
    pub fn number_width(&self, largest: u64) -> Result<usize, String> {
        let needed = largest.to_string().len();
        match self.pieces.iter().find_map(|piece| if let Piece::Number(width) = piece { Some(*width) } else { None }) {
            Some(Some(width)) if width < needed => {
                Err(format!("{{#:{width}}} 放不下最大的編號 {largest}（需要 {needed} 位）"))
            }
            Some(Some(width)) => Ok(width),
            _ => Ok(needed.max(MIN_AUTO_WIDTH)),
        }
    }

    /// 代入編號（已補零）、標題（已還原）與檔名
    pub fn render(&self, number: &str, title: &str, file: &str) -> String {
        let mut rendered = String::new();
        for piece in &self.pieces {
            let text = match piece {
                Piece::Literal(text) => text.as_str(),
                Piece::Number(_) => number,
                Piece::Title => title,
                Piece::File => file,
            };
            rendered.push_str(text);
        }
        rendered
    }

    /// 目前標題已符合這個樣板時，還原出原本的 `{title}`：開頭的字面從標題開頭比、結尾的字面從標題結尾比，
    /// `{file}` 代入檔名、`{#}` 是一個以上的數字（不看位數），剩下的就是 `{title}`。
    /// 任一段不符、剩下是空的，或樣板沒有 `{title}`（不需要還原）時回傳 `None`
    pub fn restore(&self, current: &str, file: &str) -> Option<Restored> {
        let resolved: Vec<Piece> = self
            .pieces
            .iter()
            .map(|piece| if *piece == Piece::File { Piece::Literal(file.to_owned()) } else { piece.clone() })
            .collect();
        let title_index = resolved.iter().position(|piece| *piece == Piece::Title)?;
        let (before, after) = (resolved.get(..title_index)?, resolved.get(title_index + 1..)?);
        let (title_start, leading_number) = match_prefix(before, current)?;
        let (title_end, trailing_number) =
            (title_start..=current.len()).rev().filter(|start| current.is_char_boundary(*start)).find_map(|start| {
                let (length, number) = match_prefix(after, current.get(start..)?)?;
                (start + length == current.len()).then_some((start, number))
            })?;
        let title = current.get(title_start..title_end).filter(|title| !title.is_empty())?;
        Some(Restored { title: title.to_owned(), number: leading_number.or(trailing_number) })
    }
}

/// pieces 依序對上 text 的開頭時，回傳用掉的位元組數與 `{#}` 對到的數字；數字先試最長的
fn match_prefix(pieces: &[Piece], text: &str) -> Option<(usize, Option<String>)> {
    let Some((first, rest)) = pieces.split_first() else {
        return Some((0, None));
    };
    match first {
        Piece::Literal(literal) => {
            let remaining = text.strip_prefix(literal.as_str())?;
            match_prefix(rest, remaining).map(|(length, number)| (literal.len() + length, number))
        }
        Piece::Number(_) => {
            let digits = text.chars().take_while(char::is_ascii_digit).count();
            (1..=digits).rev().find_map(|length| {
                let (number, remaining) = (text.get(..length)?, text.get(length..)?);
                match_prefix(rest, remaining).map(|(used, _)| (length + used, Some(number.to_owned())))
            })
        }
        Piece::Title | Piece::File => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(text: &str) -> Template {
        Template::parse(text).unwrap_or_else(|error| panic!("{text}：{error}"))
    }

    #[test]
    fn renders_each_placeholder() {
        for (text, expected) in [
            ("春演-{#} {title}", "春演-07 山谷之歌"),
            ("{#}. {title}", "07. 山谷之歌"),
            ("{title} ({#})", "山谷之歌 (07)"),
            ("{file}", "small-town"),
            ("{#} {file}", "07 small-town"),
            ("{{{#}}} {title}", "{07} 山谷之歌"),
            ("  {#} {title}  ", "07 山谷之歌"),
        ] {
            assert_eq!(template(text).render("07", "山谷之歌", "small-town"), expected, "{text}");
        }
    }

    #[test]
    fn rejects_bad_syntax_with_position() {
        for (text, needle) in [
            ("{#} {Title}", "第 5 個字的「{Title}」"),
            ("{#} { title }", "第 5 個字的「{ title }」"),
            ("{#} {name}", "{name}"),
            ("{#:0} {title}", "{#:0}"),
            ("{#:10} {title}", "{#:10}"),
            ("春演 {title", "第 4 個字的「{」沒有對應"),
            ("春演} {title}", "第 3 個字的「}」落單"),
            ("{#}{title}", "第 4 個字"),
            ("{title}{#:3}", "之間至少要有一個字"),
            ("{file}{#}", "之間至少要有一個字"),
            ("{#} {title} {#}", "{#} 重複"),
            ("{title} {title}", "{title} 重複"),
            ("{file}-{file}", "{file} 重複"),
            ("春演", "至少要有"),
            ("{{#}}", "至少要有"),
            ("{#}\t{title}", "控制字元"),
        ] {
            let error = Template::parse(text).err().unwrap_or_default();
            assert!(error.contains(needle), "{text} → {error}");
        }
    }

    #[test]
    fn number_width() {
        for (text, largest, expected) in [
            ("{#} {title}", 9, Ok(2)),
            ("{#} {title}", 99, Ok(2)),
            ("{#} {title}", 100, Ok(3)),
            ("{#:3} {title}", 9, Ok(3)),
            ("{#:1} {title}", 9, Ok(1)),
            ("{#:1} {title}", 10, Err("{#:1} 放不下最大的編號 10（需要 2 位）".to_owned())),
        ] {
            assert_eq!(template(text).number_width(largest), expected, "{text} {largest}");
        }
    }

    #[test]
    fn restores_title_and_old_number() {
        for (text, current, expected) in [
            ("春演-{#} {title}", "春演-2046 年的愛", Some(("年的愛", Some("2046")))),
            ("春演-{#} {title}", "春演-7 山谷", Some(("山谷", Some("7")))),
            ("{title} ({#})", "山谷 (2) (12)", Some(("山谷 (2)", Some("12")))),
            ("《{title}》", "《山谷》", Some(("山谷", None))),
            ("{file} - {title}", "small-town - 山谷", Some(("山谷", None))),
            ("{title}", "山谷", Some(("山谷", None))),
            // 任一段不符就視為沒套過
            ("春演-{#} {title}", "春演-山谷", None),
            ("春演-{#} {title}", "春演-07山谷", None),
            ("{title} ({#})", "山谷 ()", None),
            ("{file} - {title}", "other - 山谷", None),
            // 還原後是空的也視為沒套過
            ("{#} {title}", "07 ", None),
            // 沒有 {title} 不需要還原
            ("{#} {file}", "07 small-town", None),
        ] {
            let restored = template(text).restore(current, "small-town");
            let expected =
                expected.map(|(title, number)| Restored { title: title.to_owned(), number: number.map(str::to_owned) });
            assert_eq!(restored, expected, "{text}｜{current}");
        }
    }
}
