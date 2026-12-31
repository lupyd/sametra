//! What a page says about itself before any script runs: its title, summary,
//! preview and text, for search engines and for the cards chat apps show when a
//! link is shared. The app is one static page that draws itself in the browser;
//! the node writes the topic or person at that address into the page it sends.
//!
//! Everything comes from what this node holds: reading a page never searches
//! the network and never counts as a view.

use crate::api::{self, PageItem};
use crate::event::{Id, parse_pubkey};
use crate::node::Node;
use serde_json::json;
use std::fmt::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Stands for this node's address in the built pages (web/src/components/Head.astro).
const ORIGIN: &str = "__ORIGIN__";
/// The part of the app's `<head>` that is about the page.
const HEAD: (&str, &str) = ("<!--page-->", "<!--/page-->");
/// Where the page's text goes, for readers without JavaScript.
const TEXT: &str = "<!--text-->";
/// Topics in the sitemap, and how long the list is kept.
const LISTED: usize = 5000;
const LIST_AGE: Duration = Duration::from_secs(60);
/// Topics and replies named in a page's text.
const LINKS: usize = 50;

/// A topic as the front page and the sitemap list it.
pub struct Topic {
    pub id: Id,
    pub title: String,
    pub created_at: u64,
}

/// This node's address as the reader used it. A proxy in front says whether they
/// came over HTTPS; without word from it, a plain domain name is taken for HTTPS.
/// `None` when the Host header isn't an address.
pub fn origin(host: Option<&str>, proto: Option<&str>) -> Option<String> {
    let host = host?.trim();
    let ok = !host.is_empty()
        && host.len() <= 255
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c));
    if !ok {
        return None;
    }
    let https = match proto.map(|p| p.split(',').next().unwrap_or("").trim()) {
        Some(p) if p.eq_ignore_ascii_case("https") => true,
        Some(p) if p.eq_ignore_ascii_case("http") => false,
        _ => {
            !host.contains(':')
                && host.contains('.')
                && host.bytes().any(|c| c.is_ascii_alphabetic())
        }
    };
    let host = host.to_ascii_lowercase();
    Some(format!("{}://{host}", if https { "https" } else { "http" }))
}

/// A static page, with this node's address in it.
pub fn fixed(html: &str, origin: &str) -> String {
    html.replace(ORIGIN, origin)
}

/// The app's page at `path`: about the topic or person there, when this node
/// holds them.
pub fn app(node: &Arc<Node>, html: &str, path: &str, origin: &str) -> String {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let page = match parts[..] {
        [""] | ["index.html"] => Page {
            text: front(node),
            ..Page::default()
        },
        ["t", id] => Id::from_hex(id)
            .and_then(|id| topic(node, &id, origin))
            .unwrap_or_else(Page::hidden),
        ["u", pk] => person(node, pk, origin).unwrap_or_else(Page::hidden),
        ["help"] => Page::default(),
        // your own pages, tools, and addresses with nothing at them
        _ => Page::hidden(),
    };
    let mut out = String::with_capacity(html.len() + page.head.len() + page.text.len() + 64);
    match (html.find(HEAD.0), html.find(HEAD.1)) {
        (Some(a), Some(b)) if a < b && !page.head.is_empty() => {
            out.push_str(&html[..a]);
            out.push_str(&page.head);
            out.push_str(&html[b + HEAD.1.len()..]);
        }
        (_, Some(b)) => {
            out.push_str(&html[..b]);
            if page.hidden {
                out.push_str(NOINDEX);
            }
            out.push_str(&html[b + HEAD.1.len()..]);
        }
        _ => out.push_str(html),
    }
    // the built page's own address placeholders first, so that what people
    // wrote (added next) is never rewritten
    let (before, after) = out.split_once(TEXT).unwrap_or((&out, ""));
    if after.is_empty() {
        return fixed(before, origin);
    }
    format!(
        "{}{}{}",
        fixed(before, origin),
        page.text,
        fixed(after, origin)
    )
}

const NOINDEX: &str = r#"<meta name="robots" content="noindex">"#;

#[derive(Default)]
struct Page {
    /// replaces the page's own head part; empty keeps it
    head: String,
    text: String,
    hidden: bool,
}
impl Page {
    fn hidden() -> Page {
        Page {
            hidden: true,
            ..Page::default()
        }
    }
}

fn front(node: &Arc<Node>) -> String {
    let list = topics(node);
    let mut s = String::from("<noscript><h1>Topics</h1><ul>");
    for t in list.iter().take(LINKS) {
        let _ = write!(s, r#"<li><a href="/t/{}">{}</a></li>"#, t.id, esc(&t.title));
    }
    s.push_str(
        r#"</ul><p><a href="/about">About Sametra</a> <a href="/docs">Docs</a></p></noscript>"#,
    );
    s
}

fn topic(node: &Arc<Node>, id: &Id, origin: &str) -> Option<Page> {
    let (it, parent, replies) = api::page_topic(node, id, LINKS)?;
    let text = plain(&it.text);
    let title = title_of(&it, &text);
    let summary = match clip(&text, 200) {
        s if s.is_empty() => format!("A topic by {} on Sametra.", it.author),
        s => s,
    };
    let url = format!("{origin}/t/{id}");
    let author = format!("{origin}/u/{}", it.pubkey);
    let date = iso(it.created_at);
    let ld = json!({
        "@context": "https://schema.org",
        "@type": "DiscussionForumPosting",
        "headline": clip(&title, 110),
        "text": clip(&text, 5000),
        "url": url,
        "datePublished": date,
        "author": { "@type": "Person", "name": it.author, "url": author },
        "interactionStatistic": {
            "@type": "InteractionCounter",
            "interactionType": "https://schema.org/CommentAction",
            "userInteractionCount": it.replies,
        },
    });
    let mut head = tags(
        &format!("{title} · Sametra"),
        &title,
        &summary,
        &url,
        "article",
    );
    let _ = write!(
        head,
        r#"<meta property="article:published_time" content="{date}"><meta name="author" content="{}"><script type="application/ld+json">{}</script>"#,
        esc(&it.author),
        ld.to_string().replace('<', "\\u003c"),
    );
    if it.low_trust {
        head.push_str(NOINDEX);
    }
    let mut s = String::from("<noscript><article>");
    if let Some(p) = parent {
        let _ = write!(
            s,
            r#"<p>In reply to <a href="/t/{}">{}</a></p>"#,
            p.id,
            esc(&title_of(&p, &plain(&p.text)))
        );
    }
    let _ = write!(
        s,
        r#"<h1>{}</h1><p>By <a href="/u/{}">{}</a>, {date}</p><p>{}</p>"#,
        esc(&title),
        it.pubkey,
        esc(&it.author),
        esc(&text)
    );
    if !replies.is_empty() {
        s.push_str("<h2>Replies</h2><ul>");
        for r in &replies {
            let text = plain(&r.text);
            let _ = write!(
                s,
                r#"<li><a href="/t/{}">{}</a> by {}: {}</li>"#,
                r.id,
                esc(&title_of(r, &text)),
                esc(&r.author),
                esc(&clip(&text, 300))
            );
        }
        s.push_str("</ul>");
    }
    s.push_str("</article></noscript>");
    Some(Page {
        head,
        text: s,
        hidden: false,
    })
}

fn person(node: &Arc<Node>, pk: &str, origin: &str) -> Option<Page> {
    let pk = parse_pubkey(pk)?;
    let p = api::page_person(node, &pk);
    if p.name.is_empty() {
        return None; // nothing said about them: nothing to show in a search
    }
    let about = clip(&one_line(&p.about), 200);
    let summary = if about.is_empty() {
        format!(
            "{} on Sametra: what they posted and how others rate it.",
            p.name
        )
    } else {
        about
    };
    let url = format!("{origin}/u/{}", pk.hex());
    let title = format!("{} · Sametra", p.name);
    Some(Page {
        head: tags(&title, &p.name, &summary, &url, "profile"),
        text: format!(
            "<noscript><h1>{}</h1><p>{}</p></noscript>",
            esc(&p.name),
            esc(&p.about)
        ),
        hidden: false,
    })
}

fn tags(title: &str, name: &str, summary: &str, url: &str, kind: &str) -> String {
    let (title, name, summary) = (esc(title), esc(name), esc(summary));
    format!(
        r#"<title>{title}</title><meta name="description" content="{summary}"><link rel="canonical" href="{url}"><meta property="og:type" content="{kind}"><meta property="og:title" content="{name}"><meta property="og:description" content="{summary}"><meta property="og:url" content="{url}">"#
    )
}

/// The leading topics that aren't distrusted, best first; built at most once a minute.
fn topics(node: &Arc<Node>) -> Arc<Vec<Topic>> {
    let mut kept = node.front.lock();
    if let Some((at, list)) = &*kept
        && at.elapsed() < LIST_AGE
    {
        return list.clone();
    }
    let list: Vec<Topic> = api::page_topics(node, LISTED)
        .into_iter()
        .map(|it| Topic {
            title: title_of(&it, &plain(&it.text)),
            id: it.id,
            created_at: it.created_at,
        })
        .collect();
    let list = Arc::new(list);
    *kept = Some((Instant::now(), list.clone()));
    list
}

pub fn robots(origin: &str) -> String {
    format!("User-agent: *\nAllow: /\n\nSitemap: {origin}/sitemap.xml\n")
}

/// Every static page and the leading topics. `pages` are the built files' paths.
pub fn sitemap<'a>(node: &Arc<Node>, pages: impl Iterator<Item = &'a str>, origin: &str) -> String {
    let mut s = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">"#,
    );
    for p in pages.filter_map(|p| p.strip_suffix("/index.html")) {
        let p = if p.is_empty() { "/" } else { p };
        let _ = write!(s, "<url><loc>{origin}{p}</loc></url>");
    }
    for t in topics(node).iter() {
        let _ = write!(
            s,
            "<url><loc>{origin}/t/{}</loc><lastmod>{}</lastmod></url>",
            t.id,
            iso(t.created_at)
        );
    }
    s.push_str("</urlset>\n");
    s
}

fn title_of(it: &PageItem, text: &str) -> String {
    match one_line(&it.title) {
        t if !t.is_empty() => t,
        _ => match clip(text, 80) {
            t if t.is_empty() => format!("A post by {}", it.author),
            t => t,
        },
    }
}

/// Markdown as a line of plain text.
fn plain(md: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser};
    let mut s = String::with_capacity(md.len());
    for e in Parser::new_ext(md, Options::ENABLE_TABLES | Options::ENABLE_MATH) {
        match e {
            Event::Text(t) | Event::Code(t) | Event::InlineMath(t) | Event::DisplayMath(t) => {
                s.push_str(&t)
            }
            Event::SoftBreak | Event::HardBreak | Event::Rule => s.push(' '),
            // the end of a word's emphasis or link is not the end of the word
            Event::End(t) if !inline(&t) => s.push(' '),
            _ => {}
        }
    }
    one_line(&s)
}

fn inline(t: &pulldown_cmark::TagEnd) -> bool {
    use pulldown_cmark::TagEnd::*;
    matches!(t, Emphasis | Strong | Strikethrough | Link | Image)
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `max` characters, cut between words.
fn clip(s: &str, max: usize) -> String {
    let Some((end, _)) = s.char_indices().nth(max) else {
        return s.to_string();
    };
    let cut = &s[..end];
    let cut = match cut.rfind(' ') {
        Some(i) if i > end / 2 => &cut[..i],
        _ => cut,
    };
    format!("{}…", cut.trim_end_matches([' ', ',', '.', ';', ':']))
}

/// Text as it goes into HTML, attributes included.
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// Seconds since 1970 as an ISO 8601 time in UTC.
fn iso(secs: u64) -> String {
    // days to a civil date, counting years from March (Howard Hinnant's algorithm)
    let secs = secs.min(253_402_300_799); // the end of the year 9999
    let (z, t) = (secs / 86400 + 719_468, secs % 86400);
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        t / 3600,
        t / 60 % 60,
        t % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        let o = |h, p| origin(Some(h), p);
        assert_eq!(
            o("Sametra.example", None).unwrap(),
            "https://sametra.example"
        );
        assert_eq!(o("a.example", Some("http")).unwrap(), "http://a.example");
        assert_eq!(
            o("a.example:8443", Some("https, http")).unwrap(),
            "https://a.example:8443"
        );
        for h in ["localhost", "127.0.0.1", "127.0.0.1:42424", "[::1]:42424"] {
            assert_eq!(o(h, None).unwrap(), format!("http://{h}"));
        }
        for h in ["", "a\"><script>", "a b", "a/b", "a@b"] {
            assert_eq!(o(h, None), None, "{h:?}");
        }
        assert_eq!(origin(None, None), None);
    }

    #[test]
    fn text_and_dates() {
        assert_eq!(
            plain("# Big\n\nSome **bo**ld [link](http://x)\nand `code`.\n\n- a\n- b"),
            "Big Some bold link and code. a b"
        );
        assert_eq!(plain("<script>x</script>"), "", "raw HTML is not text");
        assert_eq!(clip("one two three", 9), "one two…");
        assert_eq!(clip("ééééé", 3), "ééé…");
        assert_eq!(clip("short", 9), "short");
        assert_eq!(esc(r#"<a b="c">&'"#), "&lt;a b=&quot;c&quot;&gt;&amp;&#39;");
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso(1_798_675_199), "2026-12-30T23:59:59Z");
    }
}
