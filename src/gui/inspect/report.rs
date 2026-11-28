//! 檢查模式複製的文字：從點擊位置上的元件排出可以貼到聊天的純文字（純函式）。

use crate::gui::nav::NavPage;

/// 每個值最多帶幾個字，超過就截斷加「…」
const VALUE_LIMIT: usize = 200;

/// Slint 內建的元素；路徑只列自己寫的元件。`MenuBar`：沒有系統選單列的環境（測試後端）它包住整個視窗
const BUILTIN_TYPES: [&str; 17] = [
    "MenuBar",
    "",
    "Rectangle",
    "TouchArea",
    "FocusScope",
    "HorizontalLayout",
    "VerticalLayout",
    "GridLayout",
    "FlexboxLayout",
    "Text",
    "TextInput",
    "Image",
    "Flickable",
    "Path",
    "Timer",
    "ContextMenuInternal",
    "Empty",
];

/// 視窗上的矩形（邏輯座標）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    fn contains_point(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// 元件在輔助功能上的角色：按鈕、輸入框這類可以操作的（帶中文名稱）、文字、圖示、其他
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Control(&'static str),
    Text,
    Image,
    Other,
}

/// 畫面上的一個元素（Slint 除錯資訊與輔助功能屬性）
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// 元件型別名稱（例：`ActionButton`）；內建元素是 `Rectangle` 這類名稱或空字串
    pub type_name: String,
    /// `元件::id`（例：`NavItem::touch`）；沒有 id 時是空字串
    pub id: String,
    pub role: Role,
    pub label: Option<String>,
    pub value: Option<String>,
    pub enabled: Option<bool>,
    pub rect: Rect,
}

impl Element {
    fn is_component(&self) -> bool {
        !BUILTIN_TYPES.contains(&self.type_name.as_str())
    }
}

/// 會裁掉超出範圍子元素的捲動區域
const CLIPPING_TYPE: &str = "Flickable";

/// 從整棵元素樹（前序：父元素在子元素前面，後畫的在後面）找出點 (x, y) 上由外到內的元素。
///
/// 最上層的是前序裡最後一個包含這個點的元素（對話框開著時是對話框裡的元素，不是底下的頁面），
/// 但捲出捲動區域、被裁掉看不到的不算；回傳它和包住它的元素。`is_ancestor(外, 內)` 回答兩個索引的祖先關係。
pub fn chain_at(elements: &[Element], x: f32, y: f32, is_ancestor: impl Fn(usize, usize) -> bool) -> Vec<Element> {
    let inside: Vec<usize> = (0..elements.len())
        .filter(|&index| {
            elements.get(index).is_some_and(|element| !element.rect.is_empty() && element.rect.contains_point(x, y))
        })
        .collect();
    let clipping: Vec<usize> = (0..elements.len())
        .filter(|index| !inside.contains(index))
        .filter(|&index| elements.get(index).is_some_and(|element| element.type_name == CLIPPING_TYPE))
        .collect();
    let visible = |index: usize| !clipping.iter().any(|&clip| is_ancestor(clip, index));
    let Some(top) = inside.iter().rev().copied().find(|&index| visible(index)) else { return Vec::new() };
    inside
        .iter()
        .filter(|&&index| index == top || is_ancestor(index, top))
        .filter_map(|&index| elements.get(index).cloned())
        .collect()
}

/// 點到的是哪一個：最內層可以操作的元件（按鈕、輸入框…），沒有就最內層的文字或圖示，再沒有就最內層的元素
fn target_index(chain: &[Element]) -> Option<usize> {
    let innermost = |wanted: fn(Role) -> bool| chain.iter().rposition(|element| wanted(element.role));
    innermost(|role| matches!(role, Role::Control(_)))
        .or_else(|| innermost(|role| matches!(role, Role::Text | Role::Image)))
        .or_else(|| chain.len().checked_sub(1))
}

/// 點擊當下視窗的狀態
#[derive(Debug, Clone, PartialEq)]
pub struct Context {
    pub version: String,
    pub commit: Option<String>,
    pub page: i32,
    /// 書庫頁側欄目前的分頁名稱
    pub sidebar_tab: Option<String>,
    pub selected: usize,
    pub window_width: f32,
    pub window_height: f32,
    pub dark: bool,
    pub x: f32,
    pub y: f32,
}

fn truncated(text: &str) -> String {
    let flat = text.replace('\n', "⏎");
    if flat.chars().count() <= VALUE_LIMIT {
        return flat;
    }
    let mut kept: String = flat.chars().take(VALUE_LIMIT).collect();
    kept.push('…');
    kept
}

fn page_line(context: &Context) -> String {
    let page = NavPage::from_index(context.page).map_or("（不明）", NavPage::name);
    let mut parts = vec![format!("頁面：{page}")];
    if let Some(tab) = &context.sidebar_tab {
        parts.push(format!("側欄分頁：{tab}"));
    }
    parts.push(match context.selected {
        0 => "沒有選書".to_owned(),
        count => format!("選了 {count} 本"),
    });
    parts.join("／")
}

/// 元件名稱：點到的元素是自己寫的元件就用它，否則用包住它的最內層元件，再加上元素自己的 id
fn component_name(chain: &[Element], index: usize) -> String {
    let target = chain.get(index);
    let owner = chain.get(..=index).and_then(|outer| outer.iter().rfind(|element| element.is_component()));
    let name = owner.map_or("AppWindow", |element| element.type_name.as_str());
    let inside = target.filter(|element| !element.is_component()).map_or_else(String::new, |element| {
        let builtin = if element.type_name.is_empty() { "元素" } else { element.type_name.as_str() };
        format!(" 裡的 {builtin}")
    });
    let id = target
        .map(|element| element.id.as_str())
        .filter(|id| !id.is_empty())
        .map_or_else(String::new, |id| format!("（{id}）"));
    format!("{name}{inside}{id}")
}

fn path_line(chain: &[Element], index: usize) -> String {
    let mut names = vec!["AppWindow"];
    for element in chain.get(..=index).unwrap_or_default().iter().filter(|element| element.is_component()) {
        if names.last() != Some(&element.type_name.as_str()) {
            names.push(&element.type_name);
        }
    }
    format!("路徑：{}", names.join(" > "))
}

fn element_lines(chain: &[Element]) -> Vec<String> {
    let Some(index) = target_index(chain) else {
        return vec!["元件：（這個位置沒有元件）".to_owned()];
    };
    let Some(target) = chain.get(index) else { return Vec::new() };
    let role = match target.role {
        Role::Control(name) => format!("（{name}）"),
        Role::Text => "（文字）".to_owned(),
        Role::Image => "（圖示）".to_owned(),
        Role::Other => "（沒有登記角色，回報最近的容器）".to_owned(),
    };
    let mut lines = vec![format!("元件：{}{role}", component_name(chain, index)), path_line(chain, index)];
    if let Some(label) = target.label.as_deref().filter(|label| !label.is_empty()) {
        lines.push(format!("文字：{}", truncated(label)));
    }
    if let Some(value) = target.value.as_deref().filter(|value| !value.is_empty()) {
        lines.push(format!("目前值：{}", truncated(value)));
    }
    if let Some(enabled) = target.enabled {
        lines.push(format!("狀態：{}", if enabled { "可用" } else { "停用" }));
    }
    let rect = target.rect;
    lines.push(format!("位置：x {:.0}、y {:.0}，大小 {:.0} × {:.0}", rect.x, rect.y, rect.width, rect.height));
    lines
}

/// 複製到剪貼簿的整段文字
pub fn report_text(context: &Context, chain: &[Element]) -> String {
    let version = context
        .commit
        .as_deref()
        .map_or_else(|| context.version.clone(), |commit| format!("{}（{commit}）", context.version));
    let mut lines = vec!["【Kobo 管理 元件資訊】".to_owned(), format!("版本：{version}"), page_line(context)];
    lines.extend(element_lines(chain));
    lines.push(format!("點擊位置：x {:.0}、y {:.0}", context.x, context.y));
    let appearance = if context.dark { "深色" } else { "淺色" };
    lines.push(format!("視窗：{:.0} × {:.0}，{appearance}", context.window_width, context.window_height));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(type_name: &str, role: Role, label: Option<&str>, rect: (f32, f32, f32, f32)) -> Element {
        Element {
            type_name: type_name.to_owned(),
            id: String::new(),
            role,
            label: label.map(str::to_owned),
            value: None,
            enabled: None,
            rect: Rect { x: rect.0, y: rect.1, width: rect.2, height: rect.3 },
        }
    }

    fn context() -> Context {
        Context {
            version: "0.1.0".to_owned(),
            commit: Some("abc1234".to_owned()),
            page: NavPage::Library.index(),
            sidebar_tab: Some("資訊".to_owned()),
            selected: 1,
            window_width: 1080.0,
            window_height: 760.0,
            dark: false,
            x: 100.0,
            y: 720.0,
        }
    }

    /// 元素樹：每個元素和它的父元素索引（前序）
    type Tree = Vec<(Option<usize>, Element)>;

    fn chain(tree: &Tree, x: f32, y: f32) -> Vec<Element> {
        let elements: Vec<Element> = tree.iter().map(|(_, element)| element.clone()).collect();
        let is_ancestor = |outer: usize, inner: usize| {
            let mut current = tree[inner].0;
            while let Some(parent) = current {
                if parent == outer {
                    return true;
                }
                current = tree[parent].0;
            }
            false
        };
        chain_at(&elements, x, y, is_ancestor)
    }

    fn names(chain: &[Element]) -> Vec<&str> {
        chain.iter().map(|element| element.type_name.as_str()).collect()
    }

    /// 側欄的「重新讀取」按鈕：`ActionButton` 裡面有文字與 `TouchArea`；右邊是總覽頁
    fn sidebar_button() -> Tree {
        let mut button = element("ActionButton", Role::Control("按鈕"), Some("重新讀取"), (16.0, 712.0, 200.0, 32.0));
        button.enabled = Some(false);
        let mut touch = element("TouchArea", Role::Other, None, (16.0, 712.0, 200.0, 32.0));
        touch.id = "ActionButton::touch".to_owned();
        vec![
            (None, element("", Role::Other, None, (0.0, 0.0, 1080.0, 760.0))),
            (Some(0), element("Sidebar", Role::Other, None, (0.0, 0.0, 232.0, 760.0))),
            (Some(1), element("Text", Role::Text, Some("Kobo 管理"), (16.0, 22.0, 200.0, 26.0))),
            (Some(1), button),
            (Some(3), element("Text", Role::Text, Some("重新讀取"), (100.0, 712.0, 52.0, 32.0))),
            (Some(3), touch),
            (Some(0), element("OverviewPage", Role::Other, None, (232.0, 0.0, 848.0, 760.0))),
        ]
    }

    #[test]
    fn report_names_the_button_its_path_text_state_and_window() {
        let chain = chain(&sidebar_button(), 100.0, 720.0);
        let expected = "【Kobo 管理 元件資訊】
版本：0.1.0（abc1234）
頁面：書庫／側欄分頁：資訊／選了 1 本
元件：ActionButton（按鈕）
路徑：AppWindow > Sidebar > ActionButton
文字：重新讀取
狀態：停用
位置：x 16、y 712，大小 200 × 32
點擊位置：x 100、y 720
視窗：1080 × 760，淺色";
        assert_eq!(report_text(&context(), &chain), expected);
    }

    #[test]
    fn a_later_sibling_covering_the_point_hides_what_is_underneath() {
        let mut tree = sidebar_button();
        // 對話框：整個視窗的遮罩，上面一個「好」按鈕
        tree.push((Some(0), element("Dialog", Role::Other, None, (0.0, 0.0, 1080.0, 760.0))));
        tree.push((Some(7), element("ActionButton", Role::Control("按鈕"), Some("好"), (60.0, 700.0, 80.0, 32.0))));
        let chain = chain(&tree, 100.0, 720.0);
        assert_eq!(names(&chain), ["", "Dialog", "ActionButton"]);
        assert!(report_text(&context(), &chain).contains("文字：好\n"));
    }

    /// 側欄：標題在上、捲動區域在下；捲動內容比捲動區域高，第一列捲到標題底下
    fn scrolled_sidebar() -> Tree {
        vec![
            (None, element("", Role::Other, None, (0.0, 0.0, 1080.0, 760.0))),
            (Some(0), element("LibrarySidebar", Role::Other, None, (700.0, 100.0, 300.0, 600.0))),
            (Some(1), element("Text", Role::Text, Some("書名"), (700.0, 100.0, 300.0, 40.0))),
            (Some(1), element("Flickable", Role::Other, None, (700.0, 140.0, 300.0, 560.0))),
            (Some(3), element("", Role::Other, None, (700.0, 90.0, 300.0, 1200.0))),
            (Some(4), element("ActionButton", Role::Control("按鈕"), Some("被捲走的"), (700.0, 90.0, 300.0, 40.0))),
            (Some(4), element("MetaField", Role::Control("輸入框"), Some("作者"), (700.0, 300.0, 300.0, 40.0))),
        ]
    }

    #[test]
    fn scrolled_content_keeps_its_ancestors_and_clipped_elements_are_skipped() {
        let tree = scrolled_sidebar();
        assert_eq!(names(&chain(&tree, 800.0, 320.0)), ["", "LibrarySidebar", "Flickable", "", "MetaField"]);
        // 標題上：被捲到標題底下的按鈕看不到，回報標題
        assert_eq!(names(&chain(&tree, 800.0, 120.0)), ["", "LibrarySidebar", "Text"]);
    }

    #[test]
    fn plain_areas_report_the_nearest_component_and_selection_counts() {
        let chain = chain(&sidebar_button(), 300.0, 300.0);
        let mut empty = context();
        empty.selected = 0;
        empty.sidebar_tab = None;
        empty.page = NavPage::Overview.index();
        empty.dark = true;
        let text = report_text(&empty, &chain);
        assert!(text.contains("頁面：總覽／沒有選書\n"), "{text}");
        for (page, expected) in
            [(NavPage::Tidy.index(), "整理"), (NavPage::Settings.index(), "裝置設定"), (7, "（不明）")]
        {
            empty.page = page;
            assert!(report_text(&empty, &chain).contains(&format!("頁面：{expected}／")), "第 {page} 頁");
        }
        assert!(
            text.contains("元件：OverviewPage（沒有登記角色，回報最近的容器）\n路徑：AppWindow > OverviewPage\n"),
            "{text}"
        );
        assert!(text.ends_with("1080 × 760，深色"), "{text}");
        let mut many = context();
        many.selected = 3;
        assert!(report_text(&many, &[]).contains("選了 3 本\n元件：（這個位置沒有元件）"));
    }

    #[test]
    fn builtin_targets_are_named_inside_their_component_with_their_id() {
        let mut tree = sidebar_button();
        tree.truncate(2);
        let mut touch = element("TouchArea", Role::Other, None, (0.0, 0.0, 232.0, 760.0));
        touch.id = "Sidebar::touch".to_owned();
        tree.push((Some(1), touch));
        let chain = chain(&tree, 5.0, 5.0);
        assert!(
            report_text(&context(), &chain).contains("元件：Sidebar 裡的 TouchArea（Sidebar::touch）（沒有登記角色")
        );
    }

    #[test]
    fn long_values_are_cut_to_the_limit_and_newlines_are_shown() {
        for (input, expected) in [
            ("短".to_owned(), "短".to_owned()),
            ("第一行\n第二行".to_owned(), "第一行⏎第二行".to_owned()),
            ("字".repeat(VALUE_LIMIT), "字".repeat(VALUE_LIMIT)),
            ("字".repeat(VALUE_LIMIT + 1), format!("{}…", "字".repeat(VALUE_LIMIT))),
        ] {
            assert_eq!(truncated(&input), expected, "輸入 {} 個字", input.chars().count());
        }
    }
}
