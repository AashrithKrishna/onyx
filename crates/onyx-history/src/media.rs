//! The Library's Media section: history pages that are an image, a video or audio, found by
//! the URL alone (a file extension, or a known video or audio site). Nothing is fetched.

use crate::url_utils::host_of;
use crate::{HistoryDb, HistoryRow, Result};

/// Newest history rows looked at; media is rare, so this reaches further back than one page.
const SCAN: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

impl MediaKind {
    pub const ALL: [MediaKind; 3] = [MediaKind::Image, MediaKind::Video, MediaKind::Audio];

    /// Plural, for the filter menu.
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Image => "Images",
            MediaKind::Video => "Videos",
            MediaKind::Audio => "Audio",
        }
    }

    /// Singular, for VoiceOver on one item.
    pub fn noun(self) -> &'static str {
        match self {
            MediaKind::Image => "Image",
            MediaKind::Video => "Video",
            MediaKind::Audio => "Audio",
        }
    }
}

const IMAGE: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "avif", "svg", "bmp", "ico", "tif", "tiff", "heic",
];
const VIDEO: &[&str] = &["mp4", "m4v", "mov", "webm", "mkv", "avi", "ogv", "m3u8"];
const AUDIO: &[&str] = &[
    "mp3", "m4a", "aac", "wav", "flac", "ogg", "oga", "opus", "aiff",
];

/// The kind for a file name or a path's last component, by extension; `None` if not media.
pub fn kind_of_filename(name: &str) -> Option<MediaKind> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    let ext = ext.as_str();
    if IMAGE.contains(&ext) {
        Some(MediaKind::Image)
    } else if VIDEO.contains(&ext) {
        Some(MediaKind::Video)
    } else if AUDIO.contains(&ext) {
        Some(MediaKind::Audio)
    } else {
        None
    }
}

/// The kind a page URL stands for: a direct media file, or a watch or listen page on a
/// well-known site. Only `http`, `https` and `file` pages count.
pub fn kind_of_url(raw: &str) -> Option<MediaKind> {
    let url = url::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "file") {
        return None;
    }
    if let Some(kind) = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .and_then(kind_of_filename)
    {
        return Some(kind);
    }
    let host = host_of(raw)?;
    let on = |site: &str| host == site || host.ends_with(&format!(".{site}"));
    let path = url.path();
    if (on("youtube.com") && (path == "/watch" || path.starts_with("/shorts/")))
        || host == "youtu.be"
        || (on("vimeo.com")
            && path
                .trim_matches('/')
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit()))
    {
        Some(MediaKind::Video)
    } else if on("soundcloud.com") && path.trim_matches('/').matches('/').count() >= 1
        || host == "open.spotify.com"
            && ["/track/", "/episode/", "/album/"]
                .iter()
                .any(|p| path.starts_with(p))
    {
        Some(MediaKind::Audio)
    } else {
        None
    }
}

/// A history page that is media.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaItem {
    pub row: HistoryRow,
    pub kind: MediaKind,
}

impl HistoryDb {
    /// Up to `limit` media pages, newest first, of one `kind` or of all kinds for `None`.
    pub fn media(&self, kind: Option<MediaKind>, limit: usize) -> Result<Vec<MediaItem>> {
        Ok(self
            .recent(SCAN, 0)?
            .into_iter()
            .filter_map(|row| {
                Some(MediaItem {
                    kind: kind_of_url(&row.url)?,
                    row,
                })
            })
            .filter(|m| kind.is_none_or(|k| k == m.kind))
            .take(limit)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Visit;

    fn k(url: &str) -> Option<MediaKind> {
        kind_of_url(url)
    }

    #[test]
    fn direct_files_are_classified_by_extension_ignoring_case_and_query() {
        assert_eq!(k("https://a.test/cat.JPG?w=200"), Some(MediaKind::Image));
        assert_eq!(k("https://a.test/x/clip.mp4#t=3"), Some(MediaKind::Video));
        assert_eq!(k("https://a.test/song.flac"), Some(MediaKind::Audio));
        assert_eq!(k("file:///Users/me/Movies/a.mov"), Some(MediaKind::Video));
    }

    #[test]
    fn ordinary_pages_are_not_media() {
        assert_eq!(k("https://a.test/"), None);
        assert_eq!(k("https://a.test/page.html"), None);
        assert_eq!(k("https://a.test/jpg"), None);
        assert_eq!(k("https://a.test/archive.tar.gz"), None);
        assert_eq!(k("not a url"), None);
        assert_eq!(k("javascript:void(0).png"), None);
        assert_eq!(k("data:image/png;base64,AAAA"), None);
    }

    #[test]
    fn known_sites_count_when_the_page_is_the_media() {
        assert_eq!(
            k("https://www.youtube.com/watch?v=abc"),
            Some(MediaKind::Video)
        );
        assert_eq!(
            k("https://www.youtube.com/shorts/abc"),
            Some(MediaKind::Video)
        );
        assert_eq!(k("https://youtu.be/abc"), Some(MediaKind::Video));
        assert_eq!(k("https://vimeo.com/12345"), Some(MediaKind::Video));
        assert_eq!(
            k("https://open.spotify.com/track/xyz"),
            Some(MediaKind::Audio)
        );
        assert_eq!(
            k("https://soundcloud.com/artist/track"),
            Some(MediaKind::Audio)
        );
        assert_eq!(k("https://www.youtube.com/"), None);
        assert_eq!(k("https://www.youtube.com/feed/subscriptions"), None);
        assert_eq!(k("https://vimeo.com/about"), None);
        assert_eq!(k("https://soundcloud.com/artist"), None);
        assert_eq!(k("https://notyoutube.com/watch"), None);
    }

    #[test]
    fn filenames_are_classified_for_downloads() {
        assert_eq!(kind_of_filename("holiday.PNG"), Some(MediaKind::Image));
        assert_eq!(kind_of_filename("talk.m4a"), Some(MediaKind::Audio));
        assert_eq!(kind_of_filename("README"), None);
        assert_eq!(kind_of_filename("setup.dmg"), None);
    }

    #[test]
    fn media_lists_newest_first_and_filters_by_kind() {
        let mut d = HistoryDb::open_in_memory("p").unwrap();
        for (url, at) in [
            ("https://a.test/old.png", 10),
            ("https://a.test/page", 20),
            ("https://a.test/new.mp4", 30),
            ("https://a.test/mid.mp3", 25),
        ] {
            d.record_visit(
                &Visit {
                    url,
                    title: "t",
                    at,
                },
                false,
            )
            .unwrap();
        }
        let all: Vec<_> = d
            .media(None, 10)
            .unwrap()
            .into_iter()
            .map(|m| m.row.url)
            .collect();
        assert_eq!(
            all,
            [
                "https://a.test/new.mp4",
                "https://a.test/mid.mp3",
                "https://a.test/old.png"
            ]
        );
        let video = d.media(Some(MediaKind::Video), 10).unwrap();
        assert_eq!(video.len(), 1);
        assert_eq!(video[0].kind, MediaKind::Video);
        assert_eq!(d.media(None, 2).unwrap().len(), 2);
    }

    #[test]
    fn private_visits_never_appear() {
        let mut d = HistoryDb::open_in_memory("p").unwrap();
        d.record_visit(
            &Visit {
                url: "https://a.test/x.png",
                title: "t",
                at: 1,
            },
            true,
        )
        .unwrap();
        assert!(d.media(None, 10).unwrap().is_empty());
    }
}
