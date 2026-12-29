use std::path::{Component, Path, PathBuf, Prefix};
use std::{io, ops::Range};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkTarget {
    Web(String),
    Local(PathBuf),
}

#[derive(Eq, PartialEq)]
pub struct TerminalLink {
    pub target: LinkTarget,
    pub cells: Vec<Range<usize>>,
}

pub fn resolve_local(path: &Path, cwd: &Path, project_root: Option<&Path>) -> io::Result<PathBuf> {
    let candidate = cwd.join(path);
    match candidate.metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_absolute() => {
            if let Some(root) = project_root.filter(|root| *root != cwd) {
                let fallback = root.join(path);
                fallback.metadata()?;
                return Ok(fallback);
            }
            Err(error)
        }
        result => result.map(|_| candidate),
    }
}

// vt100 exposes one viewport at a time. Read beyond its edges only when a
// logical line wraps into the visible grid.
pub fn visible_links(screen: &mut vt100::Screen) -> Vec<TerminalLink> {
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    let saved = screen.scrollback();
    let mut line = LogicalLine::default();
    let mut links = Vec::new();
    let mut wrapped_prefix = 0;
    while saved + wrapped_prefix < screen.scrollback_len() {
        screen.set_scrollback(saved + wrapped_prefix + 1);
        if !screen.row_wrapped(0) {
            break;
        }
        wrapped_prefix += 1;
        if wrapped_prefix == 128 {
            // The beginning is outside the bounded lookback. Never open a
            // truncated token from this logical line.
            line.partial = true;
            break;
        }
    }
    if !line.partial {
        for offset in (1..=wrapped_prefix).rev() {
            screen.set_scrollback(saved + offset);
            line.append_row(screen, 0, cols, false);
        }
    }
    screen.set_scrollback(saved);
    for row in 0..rows {
        if !line.partial {
            line.append_row(screen, row, cols, true);
        }
        if !screen.row_wrapped(row) {
            line.finish(cols, &mut links);
        }
    }
    if screen.row_wrapped(rows - 1) && !line.partial {
        let mut complete = saved == 0;
        for offset in 1..=saved.min(128) {
            screen.set_scrollback(saved - offset);
            line.append_row(screen, rows - 1, cols, false);
            if !screen.row_wrapped(rows - 1) || offset == saved {
                complete = true;
                break;
            }
        }
        screen.set_scrollback(saved);
        if complete {
            line.finish(cols, &mut links);
        }
    }
    links
}

#[derive(Default)]
struct LogicalLine {
    text: String,
    visible: Vec<VisibleRow>,
    multibyte: Vec<MultibyteCell>,
    partial: bool,
}

impl LogicalLine {
    fn append_row(&mut self, screen: &vt100::Screen, row: u16, cols: u16, visible: bool) {
        let start = self.text.len();
        let first = self.multibyte.len();
        let mut next = 0;
        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                break;
            };
            if !cell.has_contents() || cell.is_wide_continuation() {
                continue;
            }
            // Materialize gaps between cells, but leave trailing blanks out of soft wraps.
            if col > next {
                self.text
                    .extend(std::iter::repeat_n(' ', usize::from(col - next)));
            }
            let contents = cell.contents();
            next = col + if cell.is_wide() { 2 } else { 1 };
            if visible && contents.len() > 1 {
                self.multibyte.push(MultibyteCell {
                    start: self.text.len(),
                    len: contents.len() as u16,
                    end_col: next,
                });
            }
            self.text.push_str(contents);
        }
        if visible && self.text.len() != start {
            self.visible.push(VisibleRow {
                row,
                bytes: start..self.text.len(),
                multibyte: first..self.multibyte.len(),
            });
        }
    }

    fn finish(&mut self, cols: u16, links: &mut Vec<TerminalLink>) {
        let cols = usize::from(cols);
        for (bytes, target) in targets(&self.text) {
            let mut cells = Vec::new();
            let first = self
                .visible
                .partition_point(|row| row.bytes.end <= bytes.start);
            for row in &self.visible[first..] {
                if row.bytes.start >= bytes.end {
                    break;
                }
                let base = usize::from(row.row) * cols;
                let start = row.column(&self.multibyte, bytes.start.max(row.bytes.start));
                let end = row.column(&self.multibyte, bytes.end.min(row.bytes.end));
                if start < end {
                    cells.push(base + start..base + end);
                }
            }
            if !cells.is_empty() {
                links.push(TerminalLink { target, cells });
            }
        }
        self.text.clear();
        self.visible.clear();
        self.multibyte.clear();
        self.partial = false;
    }
}

// ASCII runs map directly to columns. Only multi-byte cells change the
// distance between a byte offset and its column in the terminal.
struct MultibyteCell {
    start: usize,
    len: u16,
    end_col: u16,
}

struct VisibleRow {
    row: u16,
    bytes: Range<usize>,
    multibyte: Range<usize>,
}

impl VisibleRow {
    fn column(&self, cells: &[MultibyteCell], byte: usize) -> usize {
        let cells = &cells[self.multibyte.clone()];
        let end = cells.partition_point(|cell| cell.start < byte);
        if let Some(cell) = cells[..end].last() {
            usize::from(cell.end_col) + byte.saturating_sub(cell.start + usize::from(cell.len))
        } else {
            byte - self.bytes.start
        }
    }
}

const MAX_TARGET_BYTES: usize = 8192;

#[derive(Default)]
struct Quote {
    end: usize,
    path_from: usize,
    web_from: usize,
}

impl Quote {
    fn target(&mut self, text: &str, start: usize) -> Option<LinkTarget> {
        let candidate = &text[start..self.end];
        if candidate.len() > MAX_TARGET_BYTES || candidate.starts_with(['/', '\\']) {
            return None;
        }
        if start >= self.web_from && is_web(candidate) {
            return Some(LinkTarget::Web(candidate.to_owned()));
        }
        if start < self.path_from {
            return None;
        }
        if let Some(path) = local_path(candidate) {
            return Some(LinkTarget::Local(path));
        }

        // Nested openers share this suffix. A URL cannot contain whitespace.
        // A rejected relative path can only become valid by dropping an illegal
        // character, or by exposing a drive letter immediately before a colon.
        self.web_from = candidate
            .rfind(char::is_whitespace)
            .map_or(start, |i| start + i + 1);
        self.path_from = strip_location(candidate)
            .rfind(invalid_path_char)
            .map_or(self.end, |i| start + i.saturating_sub(1));
        None
    }
}

fn targets(text: &str) -> impl Iterator<Item = (Range<usize>, LinkTarget)> {
    let mut offset = 0;
    let mut marker = 0;
    // Cache the next closer for each opener. The end of the line also caches a miss.
    let mut quotes = [
        ('`', '`', Quote::default()),
        ('"', '"', Quote::default()),
        ('\'', '\'', Quote::default()),
        ('“', '”', Quote::default()),
        ('‘', '’', Quote::default()),
        ('<', '>', Quote::default()),
    ];
    std::iter::from_fn(move || {
        while let Some(first) = text[offset..].chars().next() {
            // Every URL, qualified path or filename with an extension has one of these.
            if marker <= offset {
                marker = offset + text[offset..].find(['.', '/', '\\'])?;
            }
            let start = offset;
            offset += first.len_utf8();
            if let Some((_, closing, quote)) = quotes.iter_mut().find(|(open, _, _)| *open == first)
            {
                if quote.end < offset {
                    quote.end = text[offset..]
                        .find(*closing)
                        .map_or(text.len(), |n| offset + n);
                }
                if quote.end < text.len()
                    && marker < quote.end
                    && let Some(target) = quote.target(text, offset)
                {
                    let span = offset..quote.end;
                    offset = quote.end + closing.len_utf8();
                    return Some((span, target));
                }
                // A quote may delimit prose containing several independent links.
                continue;
            }
            if is_boundary(first) || matches!(first, '(' | ')' | '[' | ']' | '*') {
                continue;
            }
            offset = start + token_len(&text[start..]);
            if marker >= offset {
                continue;
            }
            let emphasis = text[..start]
                .bytes()
                .rev()
                .take_while(|&byte| byte == b'*')
                .count();
            let token = trim_token(&text[start..offset], emphasis);
            if let Some(target) = parse_target(token) {
                return Some((start..start + token.len(), target));
            }
        }
        None
    })
}

fn is_boundary(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_control()
        || matches!(
            ch,
            '`' | '"'
                | '\''
                | '<'
                | '>'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '，'
                | '。'
                | '；'
                | '：'
                | '、'
                | '！'
                | '？'
                | '（'
                | '）'
                | '【'
                | '】'
                | '《'
                | '》'
                | '|'
                | '│'
                | '┃'
                | '║'
        )
}

fn token_len(text: &str) -> usize {
    let mut parentheses = 0;
    let mut brackets = 0;
    for (index, ch) in text.char_indices() {
        match ch {
            '(' => parentheses += 1,
            '[' => brackets += 1,
            ')' if parentheses > 0 => parentheses -= 1,
            ']' if brackets > 0 => brackets -= 1,
            ')' | ']' => return index,
            ch if is_boundary(ch) => return index,
            _ => {}
        }
    }
    text.len()
}

fn trim_token(text: &str, emphasis: usize) -> &str {
    let text = text.trim_end_matches(['.', ',', ';', ':', '!', '…']);
    let trailing_stars = text
        .bytes()
        .rev()
        .take(emphasis)
        .take_while(|&byte| byte == b'*')
        .count();
    let text = &text[..text.len() - trailing_stars];
    if let Some(path) = text
        .strip_suffix("等等")
        .or_else(|| text.strip_suffix('等'))
        && !is_web(path)
        && (path.rsplit_once('.').is_some_and(|(_, tail)| {
            let extension = tail.split(':').next().unwrap_or_default();
            looks_like_extension(extension)
        }))
        && local_path(path).is_some()
    {
        return path;
    }
    text
}

fn is_web(text: &str) -> bool {
    ["http://", "https://"].into_iter().any(|scheme| {
        text.get(..scheme.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
            && text[scheme.len()..].starts_with(|ch: char| ch.is_alphanumeric() || ch == '[')
            && !text[scheme.len()..].chars().any(char::is_whitespace)
    })
}

fn parse_target(text: &str) -> Option<LinkTarget> {
    if text.len() > MAX_TARGET_BYTES {
        return None;
    }
    if is_web(text) {
        return Some(LinkTarget::Web(text.to_owned()));
    }
    local_path(text).map(LinkTarget::Local)
}

fn looks_like_extension(text: &str) -> bool {
    (1..=16).contains(&text.len())
        && text.bytes().all(|ch| ch.is_ascii_alphanumeric())
        && text.bytes().any(|ch| ch.is_ascii_alphabetic())
}

fn strip_location(mut path: &str) -> &str {
    // A display location can end in :line or :line:column. Leave a drive colon intact.
    for _ in 0..2 {
        if let Some((base, position)) = path.rsplit_once(':')
            && !position.is_empty()
            && position.bytes().all(|ch| ch.is_ascii_digit())
        {
            path = base;
        }
    }
    path
}

fn invalid_path_char(ch: char) -> bool {
    ch.is_control() || matches!(ch, ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

fn local_path(text: &str) -> Option<PathBuf> {
    let path = strip_location(text);
    let candidate = Path::new(path);
    let drive = matches!(candidate.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::Disk(_)));
    let tail = if drive { &path[2..] } else { path };
    if tail.is_empty()
        || tail.chars().any(invalid_path_char)
        || (drive && !candidate.is_absolute())
        || (!drive && candidate.has_root())
    {
        return None;
    }
    let qualified = tail.contains(['/', '\\'])
        && (drive || tail.chars().any(|ch| ch.is_alphabetic() || ch == '.'));
    let filename = candidate
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(looks_like_extension);
    (qualified || filename).then(|| candidate.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_delimiters_keep_the_last_link_and_its_byte_range() {
        for opener in ['<', '“', '‘'] {
            let prefix = opener.to_string().repeat(30_000);
            let path = "目录/输出.rs";
            let text = format!("{prefix} {path}:42");
            let start = prefix.len() + 1;
            assert_eq!(
                targets(&text).collect::<Vec<_>>(),
                [(
                    start..start + path.len() + 3,
                    LinkTarget::Local(path.into())
                )]
            );
        }

        let text = "<<<<https://example.org> 文字 “file name.md” ‘dir/a.txt’";
        assert_eq!(
            targets(text).map(|(r, _)| &text[r]).collect::<Vec<_>>(),
            ["https://example.org", "file name.md", "dir/a.txt"]
        );
    }

    #[test]
    fn nested_quotes_preserve_valid_suffixes_and_quoted_filenames() {
        let prefix = "“".repeat(2700);
        assert!(targets(&format!("{prefix}x.rs?”")).next().is_none());
        assert!(targets(&format!("{prefix}file.123”")).next().is_none());
        for suffix in [r"C:\src\hello.rs:7:1", "HTTPS://example.org/a?b=1"] {
            let line = format!("{prefix}{suffix}”");
            assert_eq!(
                targets(&line).map(|(r, _)| &line[r]).collect::<Vec<_>>(),
                [suffix]
            );
        }
        let line = "“目录/“笔记 一.md” “? “另一份 文件.rs:7”";
        assert_eq!(
            targets(line).map(|(r, _)| &line[r]).collect::<Vec<_>>(),
            ["目录/“笔记 一.md", "另一份 文件.rs:7"]
        );
    }

    #[test]
    fn links_inside_and_after_quoted_prose_keep_distinct_ranges() {
        let text =
            "“无链接” “参考 https://a.test 和 docs/one.md” “two words.md” <https://b.test> /";
        assert_eq!(
            targets(text).map(|(r, _)| &text[r]).collect::<Vec<_>>(),
            [
                "https://a.test",
                "docs/one.md",
                "two words.md",
                "https://b.test"
            ]
        );
        assert!(
            targets("plain words，中文内容及标点 ‘hello’ <nothing>")
                .next()
                .is_none()
        );
    }

    #[test]
    fn extracts_paths_and_websites_from_terminal_prose() {
        let text = "在 workflow/02-选题.md:34 ，已入库来源卡仍停留在 sources/creators/cards/digital-life.md等。网址： **https://google.com**，另见 (https://example.org/wiki/Foo_(bar)). 本地目录 `workflow/`、`F:\\My Project\\输出`、[说明](README.md:3:8)";
        let links: Vec<_> = targets(text)
            .map(|(span, target)| (&text[span], target))
            .collect();
        assert_eq!(
            links,
            [
                (
                    "workflow/02-选题.md:34",
                    LinkTarget::Local("workflow/02-选题.md".into())
                ),
                (
                    "sources/creators/cards/digital-life.md",
                    LinkTarget::Local("sources/creators/cards/digital-life.md".into())
                ),
                (
                    "https://google.com",
                    LinkTarget::Web("https://google.com".into())
                ),
                (
                    "https://example.org/wiki/Foo_(bar)",
                    LinkTarget::Web("https://example.org/wiki/Foo_(bar)".into())
                ),
                ("workflow/", LinkTarget::Local("workflow/".into())),
                (
                    r"F:\My Project\输出",
                    LinkTarget::Local(r"F:\My Project\输出".into())
                ),
                ("README.md:3:8", LinkTarget::Local("README.md".into())),
            ]
        );
        let url = "https://example.org/?q=*filter";
        let paths = format!("**{url}** docs/guide.md等资料/目录.png");
        assert_eq!(
            targets(&paths)
                .map(|(_, target)| target)
                .collect::<Vec<_>>(),
            [
                LinkTarget::Web(url.into()),
                LinkTarget::Local("docs/guide.md等资料/目录.png".into()),
            ]
        );
        for text in [
            "2026/12/03",
            "file:///F:/unsafe.exe",
            "ssh://remote/path",
            "javascript:alert(1)",
            r"F:drive-relative.txt",
            r"\\.\device",
            r"notes.txt:stream",
        ] {
            assert!(targets(text).next().is_none(), "{text}");
        }
    }

    #[test]
    fn relative_paths_prefer_the_session_then_fall_back_to_the_project() {
        let project = Path::new(env!("CARGO_MANIFEST_DIR"));
        let cwd = project.join("src");
        let path = Path::new("main.rs");
        assert_eq!(
            resolve_local(path, &cwd, Some(project)).unwrap(),
            cwd.join(path)
        );
        let path = Path::new("Cargo.toml");
        assert_eq!(
            resolve_local(path, &cwd, Some(project)).unwrap(),
            project.join(path)
        );
        let directory = project.join("src");
        assert_eq!(
            resolve_local(&directory, &cwd, Some(project)).unwrap(),
            directory
        );
    }

    #[test]
    fn maps_multiple_links_after_wide_combining_and_unfilled_cells() {
        let mut parser = vt100::Parser::new(2.try_into().unwrap(), 48.try_into().unwrap(), 100);
        parser.process("中 a.rs e\u{301}.md 目录/b.txt\x1b[1;29Hend.rs".as_bytes());
        let links = visible_links(parser.screen_mut());
        assert_eq!(links.len(), 4);
        for (link, (name, columns)) in links.iter().zip([
            ("a.rs", 3..7),
            ("e\u{301}.md", 8..12),
            ("目录/b.txt", 13..23),
            ("end.rs", 28..34),
        ]) {
            assert_eq!(link.target, LinkTarget::Local(name.into()));
            assert_eq!(link.cells, [columns]);
        }
    }

    #[test]
    fn finds_the_whole_path_when_only_the_middle_rows_are_visible() {
        let mut parser = vt100::Parser::new(3.try_into().unwrap(), 12.try_into().unwrap(), 100);
        let path = "workflow/a-very-long-directory/another-directory/02-选题.md";
        parser.process(format!("在 `{path}:34`，结束").as_bytes());
        parser.screen_mut().set_scrollback(2);
        let links = visible_links(parser.screen_mut());
        assert_eq!(parser.screen().scrollback(), 2);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, LinkTarget::Local(path.into()));
        assert_eq!(links[0].cells, [0..12, 12..24, 24..36]);
    }

    #[test]
    fn finds_exact_width_and_wrapped_urls_on_bottom_live_row() {
        let mut parser = vt100::Parser::new(3.try_into().unwrap(), 20.try_into().unwrap(), 100);
        let exact_url = "https://example.com/";
        assert_eq!(exact_url.len(), 20);
        parser.process(format!("line1\r\nline2\r\n{exact_url}").as_bytes());
        assert_eq!(parser.screen().scrollback(), 0);
        let links = visible_links(parser.screen_mut());
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, LinkTarget::Web(exact_url.into()));
        assert_eq!(links[0].cells.len(), 1);
        assert_eq!(links[0].cells[0], 40..60);

        let mut wrapped_parser =
            vt100::Parser::new(3.try_into().unwrap(), 20.try_into().unwrap(), 100);
        let long_url = "https://example.com/very-long";
        wrapped_parser.process(format!("line1\r\n{long_url}").as_bytes());
        assert_eq!(wrapped_parser.screen().scrollback(), 0);
        assert!(wrapped_parser.screen().row_wrapped(1));
        let wrapped_links = visible_links(wrapped_parser.screen_mut());
        assert_eq!(wrapped_links.len(), 1);
        assert_eq!(wrapped_links[0].target, LinkTarget::Web(long_url.into()));
        assert_eq!(wrapped_links[0].cells, [20..40, 40..49]);
    }

    #[test]
    fn resolves_scrolled_bottom_wrap_and_suppresses_overlong_wraps() {
        let mut parser = vt100::Parser::new(2.try_into().unwrap(), 20.try_into().unwrap(), 200);
        let url = "https://example.com/12345678901234567890";
        assert_eq!(url.len(), 40);
        parser.process(format!("top\r\n{url}").as_bytes());
        parser.screen_mut().set_scrollback(1);
        assert!(parser.screen().row_wrapped(1));
        let links = visible_links(parser.screen_mut());
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, LinkTarget::Web(url.into()));
        assert_eq!(links[0].cells.len(), 1);
        assert_eq!(links[0].cells[0], 20..40);

        let mut deep = vt100::Parser::new(2.try_into().unwrap(), 10.try_into().unwrap(), 200);
        let huge = format!("https://example.com/{}", "a".repeat(1350));
        deep.process(huge.as_bytes());
        deep.screen_mut().set_scrollback(135);
        assert!(deep.screen().row_wrapped(1));
        assert!(visible_links(deep.screen_mut()).is_empty());
    }
}
