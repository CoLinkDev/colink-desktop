#[cfg(any(windows, target_os = "macos"))]
use sha2::{Digest, Sha256};

#[cfg(windows)]
use base64::{engine::general_purpose::STANDARD, Engine as _};

#[cfg(windows)]
use crate::gsmtc_service::{optional_object, with_manager_async};
#[cfg(windows)]
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};

#[cfg(windows)]
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference, InputStreamOptions};

#[cfg(windows)]
const MAX_THUMBNAIL_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct GsmTrack {
    pub fallback_track_id: Option<String>,
    pub title: String,
    pub artist: Option<String>,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub cover_data: Option<String>,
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
            if looks_like_spotify_session(&session) {
                return Ok(read_session(&session));
            }
        }

        if let Some(current) = optional_object(manager.GetCurrentSession())? {
            if looks_like_spotify_session(&current) {
                return Ok(read_session(&current));
            }
        }
        Ok(None)
    })
    .await
    .ok()
    .flatten()
}

#[cfg(target_os = "linux")]
pub async fn fetch_current_track() -> Option<GsmTrack> {
    crate::music::mpris::fetch_spotify_track().map(|track| GsmTrack {
        fallback_track_id: track.fallback_track_id,
        title: track.title,
        artist: track.artist,
        artists: track.artists,
        album: track.album,
        cover_data: None,
        duration_ms: track.duration_ms,
        progress_ms: track.progress_ms,
        paused: track.paused,
    })
}

#[cfg(target_os = "macos")]
pub async fn fetch_current_track() -> Option<GsmTrack> {
    let now_playing = crate::macos_media::now_playing().filter(|item| item.is_from("spotify"))?;
    let title = now_playing.title?;
    let artist = now_playing.artist;
    Some(GsmTrack {
        fallback_track_id: stable_track_id(
            Some(title.as_str()),
            artist.as_deref(),
            now_playing.album.as_deref(),
            now_playing.duration_ms,
        ),
        artists: split_artists(artist.as_deref()),
        title,
        artist,
        album: now_playing.album,
        cover_data: now_playing.artwork_base64,
        duration_ms: now_playing.duration_ms,
        progress_ms: now_playing.elapsed_ms,
        paused: !now_playing.playing,
    })
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub async fn fetch_current_track() -> Option<GsmTrack> {
    None
}

#[cfg(windows)]
fn read_session(session: &GlobalSystemMediaTransportControlsSession) -> Option<GsmTrack> {
    let playback = session.GetPlaybackInfo().ok()?;
    let status = playback.PlaybackStatus().ok()?;
    if matches!(
        status,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus::Closed
            | GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped
    ) {
        return None;
    }

    let props = session.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
    let timeline = session.GetTimelineProperties().ok()?;
    let title = hstring_text(props.Title().ok());
    let artist = hstring_text(props.Artist().ok());
    let album = hstring_text(props.AlbumTitle().ok());
    let cover_data = props
        .Thumbnail()
        .ok()
        .and_then(|thumbnail| read_thumbnail_base64(&thumbnail));
    let duration_ms = timespan_ms(timeline.EndTime().ok());
    let progress_ms = timespan_ms(timeline.Position().ok());
    let artists = split_artists(artist.as_deref());
    let fallback_track_id = stable_track_id(
        title.as_deref(),
        artist.as_deref(),
        album.as_deref(),
        duration_ms,
    );

    let title = title?;
    Some(GsmTrack {
        fallback_track_id,
        title,
        artist,
        artists,
        album,
        cover_data,
        duration_ms,
        progress_ms,
        paused: status != GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing,
    })
}

#[cfg(windows)]
fn looks_like_spotify_session(session: &GlobalSystemMediaTransportControlsSession) -> bool {
    let source = session
        .SourceAppUserModelId()
        .ok()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    source.contains("spotify")
}

#[cfg(windows)]
fn hstring_text(value: Option<windows::core::HSTRING>) -> Option<String> {
    value
        .map(|item| item.to_string_lossy())
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
}

#[cfg(windows)]
fn timespan_ms(value: Option<windows::Foundation::TimeSpan>) -> Option<i64> {
    value.map(|item| item.Duration / 10_000)
}

#[cfg(windows)]
fn read_thumbnail_base64(thumbnail: &IRandomAccessStreamReference) -> Option<String> {
    let stream = thumbnail.OpenReadAsync().ok()?.get().ok()?;
    let size = usize::try_from(stream.Size().ok()?).ok()?;
    if size == 0 || size > MAX_THUMBNAIL_BYTES {
        return None;
    }

    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader
        .SetInputStreamOptions(InputStreamOptions::Partial)
        .ok()?;
    let loaded = reader.LoadAsync(size as u32).ok()?.get().ok()? as usize;
    if loaded == 0 || loaded > MAX_THUMBNAIL_BYTES {
        return None;
    }

    let mut bytes = vec![0_u8; loaded];
    reader.ReadBytes(&mut bytes).ok()?;
    Some(STANDARD.encode(bytes))
}

#[cfg(any(windows, target_os = "macos"))]
fn split_artists(value: Option<&str>) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    for separator in [" / ", "、", ";", "；", ",", "，"] {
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

#[cfg(any(windows, target_os = "macos"))]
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
