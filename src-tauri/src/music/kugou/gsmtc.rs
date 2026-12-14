#[cfg(windows)]
use sha2::{Digest, Sha256};

#[cfg(windows)]
use crate::gsmtc_service::{optional_object, with_manager_async};
#[cfg(windows)]
use windows::core::Result as WinResult;
#[cfg(windows)]
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};

#[derive(Debug, Clone)]
pub struct GsmTrack {
    pub fallback_track_id: Option<String>,
    pub title: String,
    pub artist: Option<String>,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    pub progress_ms: Option<i64>,
    pub paused: bool,
}

impl GsmTrack {
    pub fn cache_key(&self) -> String {
        [
            self.title.trim(),
            self.artist.as_deref().unwrap_or_default().trim(),
            self.album.as_deref().unwrap_or_default().trim(),
            &self
                .duration_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
        ]
        .join("\u{1f}")
    }
}

#[cfg(windows)]
pub async fn fetch_current_track() -> Option<GsmTrack> {
    with_manager_async(|manager| {
        let sessions = manager.GetSessions()?;
        for index in 0..sessions.Size()? {
            let session = sessions.GetAt(index)?;
            if looks_like_kugou_session(&session)? {
                return read_session(&session);
            }
        }

        if let Some(current) = optional_object(manager.GetCurrentSession())? {
            if looks_like_kugou_session(&current)? {
                return read_session(&current);
            }
        }
        Ok(None)
    })
    .await
    .ok()
    .flatten()
}

#[cfg(not(windows))]
pub async fn fetch_current_track() -> Option<GsmTrack> {
    None
}

#[cfg(windows)]
fn read_session(
    session: &GlobalSystemMediaTransportControlsSession,
) -> WinResult<Option<GsmTrack>> {
    let playback = session.GetPlaybackInfo()?;
    let status = playback.PlaybackStatus()?;
    if matches!(
        status,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus::Closed
            | GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped
    ) {
        return Ok(None);
    }

    let props = session.TryGetMediaPropertiesAsync()?.get()?;
    let timeline = session.GetTimelineProperties()?;
    let title = hstring_text(props.Title()?);
    let artist = hstring_text(props.Artist()?);
    let album = match hstring_text(props.AlbumTitle()?) {
        Some(album) => Some(album),
        None => album_from_album_artist(hstring_text(props.AlbumArtist()?).as_deref()),
    };
    let duration_ms = useful_timespan_ms(timeline.EndTime()?);
    let progress_ms = useful_timespan_ms(timeline.Position()?);
    let artists = split_artists(artist.as_deref());
    let fallback_track_id = stable_track_id(
        title.as_deref(),
        artist.as_deref(),
        album.as_deref(),
        duration_ms,
    );

    let Some(title) = title else {
        return Ok(None);
    };
    Ok(Some(GsmTrack {
        fallback_track_id,
        title,
        artist,
        artists,
        album,
        duration_ms,
        progress_ms,
        paused: status != GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing,
    }))
}

#[cfg(windows)]
fn looks_like_kugou_session(
    session: &GlobalSystemMediaTransportControlsSession,
) -> WinResult<bool> {
    let source = session
        .SourceAppUserModelId()?
        .to_string_lossy()
        .to_lowercase();
    Ok(source.contains("kugou") || source.contains("kgmusic") || source.contains("酷狗"))
}

#[cfg(windows)]
fn hstring_text(value: windows::core::HSTRING) -> Option<String> {
    let text = value.to_string_lossy();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

#[cfg(windows)]
fn useful_timespan_ms(value: windows::Foundation::TimeSpan) -> Option<i64> {
    let ms = value.Duration / 10_000;
    (ms > 0).then_some(ms)
}

#[cfg(windows)]
fn album_from_album_artist(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    value
        .strip_prefix('《')
        .and_then(|value| value.strip_suffix('》'))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

#[cfg(windows)]
fn split_artists(value: Option<&str>) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    for separator in [" / ", "、", ";", "；", ",", "，", "&"] {
        if value.contains(separator) {
            return value
                .split(separator)
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(ToString::to_string)
                .collect();
        }
    }
    let value = value.trim();
    if value.is_empty() {
        Vec::new()
    } else {
        vec![value.to_string()]
    }
}

#[cfg(windows)]
fn stable_track_id(
    title: Option<&str>,
    artist: Option<&str>,
    album: Option<&str>,
    duration_ms: Option<i64>,
) -> Option<String> {
    let title = title.unwrap_or_default().trim();
    let artist = artist.unwrap_or_default().trim();
    if title.is_empty() && artist.is_empty() {
        return None;
    }

    let raw = [
        title,
        artist,
        album.unwrap_or_default().trim(),
        &duration_ms
            .map(|value| value.to_string())
            .unwrap_or_default(),
    ]
    .join("\u{1f}");
    Some(format!("{:x}", Sha256::digest(raw.as_bytes())))
}
