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
            line.push_row(screen, 0, -(offset as isize), cols);
        }
    }
    screen.set_scrollback(saved);
    let visible_end = usize::from(rows) * usize::from(cols);
    for row in 0..rows {
        line.push_row(screen, row, row as isize, cols);
        if !screen.row_wrapped(row) {
            line.finish(cols, visible_end, &mut links);
        }
    }
    if screen.row_wrapped(rows - 1) {
        if saved == 0 {
            line.finish(cols, visible_end, &mut links);
        } else {
            for offset in 1..=saved.min(128) {
                screen.set_scrollback(saved - offset);
                line.push_row(
                    screen,
                    rows - 1,
                    (usize::from(rows) - 1 + offset) as isize,
                    cols,
                );
                if !screen.row_wrapped(rows - 1) || offset == saved {
                    line.finish(cols, visible_end, &mut links);
                    break;
                }
            }
        }
    }
    screen.set_scrollback(saved);
    links
}

#[derive(Default)]
struct LogicalLine {
    text: String,
    glyphs: Vec<(usize, Range<isize>)>,
    partial: bool,
}

impl LogicalLine {
    fn push_row(&mut self, screen: &vt100::Screen, row: u16, logical_row: isize, cols: u16) {
        if self.partial {
            return;
        }
        let row_start = logical_row * cols as isize;
        let Some(last) = (0..cols).rfind(|&col| {
            screen
                .cell(row, col)
                .is_some_and(|cell| !cell.contents().is_empty())
        }) else {
            return;
        };
        for col in 0..=last {
            let cell = screen.cell(row, col);
            if cell.is_some_and(vt100::Cell::is_wide_continuation) {
                continue;
            }
            let start = row_start + col as isize;
            let width = if cell.is_some_and(vt100::Cell::is_wide) {
                2
            } else {
                1
            };
            self.glyphs.push((self.text.len(), start..start + width));
            match cell
                .map(vt100::Cell::contents)
                .filter(|text| !text.is_empty())
            {
                Some(text) => self.text.push_str(text),
                None => self.text.push(' '),
            }
        }
    }

    fn finish(&mut self, cols: u16, visible_end: usize, links: &mut Vec<TerminalLink>) {
        for (bytes, target) in targets(&self.text) {
            let start = self.glyphs.partition_point(|(byte, _)| *byte < bytes.start);
            let end = self.glyphs.partition_point(|(byte, _)| *byte < bytes.end);
            let mut cells: Vec<Range<usize>> = Vec::new();
            for (_, glyph) in &self.glyphs[start..end] {
                if glyph.start < 0 || glyph.start >= visible_end as isize {
                    continue;
                }
                let (start, end) = (glyph.start as usize, glyph.end as usize);
                if let Some(prior) = cells.last_mut()
                    && prior.end == start
                    && start % usize::from(cols) != 0
                {
                    prior.end = end;
                } else {
                    cells.push(start..end);
                }
            }
            if !cells.is_empty() {
                links.push(TerminalLink { target, cells });
            }
        }
        self.text.clear();
        self.glyphs.clear();
        self.partial = false;
    }
}

fn targets(text: &str) -> impl Iterator<Item = (Range<usize>, LinkTarget)> {
    let mut offset = 0;
    std::iter::from_fn(move || {
        while let Some(first) = text[offset..].chars().next() {
            let start = offset;
            offset += first.len_utf8();
            let closing = match first {
                '`' | '"' | '\'' => Some(first),
                '“' => Some('”'),
                '‘' => Some('’'),
                '<' => Some('>'),
                _ => None,
            };
            if let Some(closing) = closing
                && let Some(length) = text[offset..].find(closing)
            {
                let inner = offset..offset + length;
                if let Some(target) = parse_target(&text[inner.clone()]) {
                    offset = inner.end + closing.len_utf8();
                    return Some((inner, target));
                }
                // A quote may delimit prose containing several independent links.
                continue;
            }
            if is_boundary(first) || matches!(first, '(' | ')' | '[' | ']' | '*') {
                continue;
            }
            offset = start + token_len(&text[start..]);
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
    text.split_once("://").is_some_and(|(scheme, rest)| {
        (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            && rest.starts_with(|ch: char| ch.is_alphanumeric() || ch == '[')
            && !rest.chars().any(char::is_whitespace)
    })
}

fn parse_target(text: &str) -> Option<LinkTarget> {
    if text.len() > 8192 {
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

fn local_path(text: &str) -> Option<PathBuf> {
    let mut path = text;
    // A display location can end in :line or :line:column. Leave a drive colon intact.
    for _ in 0..2 {
        if let Some((base, position)) = path.rsplit_once(':')
            && !position.is_empty()
            && position.bytes().all(|ch| ch.is_ascii_digit())
        {
            path = base;
        }
    }
    let candidate = Path::new(path);
    let drive = matches!(candidate.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::Disk(_)));
    let tail = if drive { &path[2..] } else { path };
    if tail.is_empty()
        || tail
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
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
