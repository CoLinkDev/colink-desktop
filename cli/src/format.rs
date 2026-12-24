//! Text output. `--json` prints the wire types instead.

use chrono::{Local, TimeZone};
use colink_control::{
    BuildVariant, Device, FsEntry, FsListing, FsRoot, Message, Note, NoteAttachment, NoteSummary,
    NoteTag, NotesStorageInfo, NotesSyncOutcome, Offer, PairingCandidate, PairingRequest, Settings,
    StatusResult, Transfer, UpdateInfo,
};
use unicode_width::UnicodeWidthStr;

pub fn status(status: &StatusResult) -> String {
    let variant = match status.app.variant {
        BuildVariant::Release => "release",
        BuildVariant::Debug => "debug",
    };
    let account = status
        .account
        .as_ref()
        .map_or_else(|| "not signed in".to_string(), |account| account.username.clone());
    let device = status.device.as_ref().map_or_else(
        || "not set up".to_string(),
        |device| format!("{} ({}, {})", device.name, device.device_type, device.id),
    );
    let cloud = match (&status.cloud.last_error, status.cloud.connected) {
        (Some(error), false) => format!("{} ({error})", status.cloud.state),
        _ => status.cloud.state.clone(),
    };
    format!(
        "CoLink Desktop {} ({variant} build, pid {})\nAccount  {account}\nDevice   {device}\nCloud    {cloud}\n",
        status.app.version, status.app.pid
    )
}

pub fn devices(devices: &[Device]) -> String {
    if devices.is_empty() {
        return "No devices.\n".to_string();
    }
    let rows: Vec<[String; 5]> = devices
        .iter()
        .map(|device| {
            [
                device.name.clone(),
                device.device_type.clone(),
                if device.online { "online" } else { "offline" }.to_string(),
                device.active_route.clone().unwrap_or_else(|| "-".to_string()),
                device.id.clone(),
            ]
        })
        .collect();
    table(&["NAME", "TYPE", "STATUS", "ROUTE", "ID"], &rows)
}

pub fn messages(messages: &[Message]) -> String {
    if messages.is_empty() {
        return "No messages.\n".to_string();
    }
    let rows: Vec<[String; 4]> = messages
        .iter()
        .map(|message| {
            [
                time(message.created_at),
                device_label(message.device_name.as_deref(), &message.device_id),
                direction(&message.direction).to_string(),
                one_line(&message.text),
            ]
        })
        .collect();
    table(&["TIME", "DEVICE", "DIR", "TEXT"], &rows)
}

pub fn transfers(transfers: &[Transfer]) -> String {
    if transfers.is_empty() {
        return "No transfers.\n".to_string();
    }
    let rows: Vec<[String; 7]> = transfers
        .iter()
        .map(|transfer| {
            [
                time(transfer.updated_at),
                direction(&transfer.direction).to_string(),
                device_label(transfer.device_name.as_deref(), &transfer.device_id),
                transfer_name(transfer),
                size(transfer.size),
                transfer_status(transfer),
                transfer.id.clone(),
            ]
        })
        .collect();
    table(&["UPDATED", "DIR", "DEVICE", "NAME", "SIZE", "STATUS", "ID"], &rows)
}

pub fn transfer(transfer: &Transfer) -> String {
    let mut lines = vec![
        ("ID", transfer.id.clone()),
        ("Device", format!("{} ({})", device_label(transfer.device_name.as_deref(), &transfer.device_id), transfer.device_id)),
        ("Direction", transfer.direction.clone()),
        ("Name", transfer_name(transfer)),
        ("Size", items(transfer.size, transfer.item_count, transfer.file_count, transfer.dir_count)),
        ("Progress", format!("{} of {}", size(transfer.transferred_bytes), size(transfer.size))),
        ("Status", transfer_status(transfer)),
        ("Route", transfer.route.clone()),
    ];
    if let Some(error) = &transfer.error {
        lines.push(("Error", error.clone()));
    }
    if let Some(path) = &transfer.path {
        lines.push(("Saved to", path.clone()));
    }
    lines.push(("Created", time(transfer.created_at)));
    lines.push(("Updated", time(transfer.updated_at)));
    let width = lines.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
    lines
        .into_iter()
        .map(|(label, value)| format!("{label:<width$}  {value}\n"))
        .collect()
}

pub fn offers(offers: &[Offer]) -> String {
    if offers.is_empty() {
        return "No file offers are waiting.\n".to_string();
    }
    let rows: Vec<[String; 5]> = offers
        .iter()
        .map(|offer| {
            [
                offer.device_name.clone(),
                offer.name.clone(),
                items(offer.size, offer.item_count, offer.file_count, offer.dir_count),
                offer.purpose.clone(),
                offer.id.clone(),
            ]
        })
        .collect();
    table(&["DEVICE", "NAME", "SIZE", "PURPOSE", "ID"], &rows)
}

pub fn fs_roots(roots: &[FsRoot]) -> String {
    if roots.is_empty() {
        return "No roots.\n".to_string();
    }
    let rows: Vec<[String; 3]> = roots
        .iter()
        .map(|root| {
            let capacity = match (root.free_bytes, root.total_bytes) {
                (Some(free), Some(total)) => format!("{} / {}", size(free), size(total)),
                (Some(free), None) => format!("{} free", size(free)),
                (None, Some(total)) => size(total),
                (None, None) => "-".to_string(),
            };
            [
                root.path.clone(),
                root.label.clone().unwrap_or_else(|| "-".to_string()),
                capacity,
            ]
        })
        .collect();
    table(&["PATH", "LABEL", "FREE / TOTAL"], &rows)
}

pub fn fs_listing(listing: &FsListing) -> String {
    if listing.entries.is_empty() {
        return "Empty directory.\n".to_string();
    }
    let rows: Vec<[String; 4]> = listing
        .entries
        .iter()
        .map(|entry| {
            let name = if entry.kind == "directory" {
                format!("{}/", entry.name)
            } else {
                entry.name.clone()
            };
            let entry_size = entry.size.map_or_else(|| "-".to_string(), size);
            let modified = entry.modified.map_or_else(|| "-".to_string(), time);
            [fs_entry_kind(entry), entry_size, modified, name]
        })
        .collect();
    table(&["TYPE", "SIZE", "MODIFIED", "NAME"], &rows)
}

fn fs_entry_kind(entry: &FsEntry) -> String {
    let mut flags = Vec::new();
    if entry.hidden {
        flags.push("hidden");
    }
    if entry.readonly {
        flags.push("readonly");
    }
    if flags.is_empty() {
        entry.kind.clone()
    } else {
        format!("{} ({})", entry.kind, flags.join(", "))
    }
}

pub fn notes(notes: &[NoteSummary]) -> String {
    if notes.is_empty() {
        return "No notes.\n".to_string();
    }
    let rows: Vec<[String; 5]> = notes
        .iter()
        .map(|note| {
            let status = if note.conflict { "conflict" } else { note.sync_state.as_str() };
            let tags = if note.tags.is_empty() {
                "-".to_string()
            } else {
                note.tags.join(", ")
            };
            [
                note.id.clone(),
                one_line(&note.title),
                tags,
                time(note.updated_at),
                status.to_string(),
            ]
        })
        .collect();
    table(&["ID", "TITLE", "TAGS", "UPDATED", "STATUS"], &rows)
}

pub fn note(note: &Note) -> String {
    let tags = if note.tags.is_empty() {
        "-".to_string()
    } else {
        note.tags.join(", ")
    };
    let status = if note.conflict { "conflict" } else { note.sync_state.as_str() };
    let mut output = format!(
        "Title   {}\nTags    {tags}\nStatus  {status}\n\n{}\n",
        note.title, note.markdown
    );
    if note.conflict
        && (note.conflict_title.is_some()
            || note.conflict_markdown.is_some()
            || note.conflict_tags.is_some())
    {
        let remote_title = note.conflict_title.as_deref().unwrap_or("-");
        let remote_tags = note
            .conflict_tags
            .as_ref()
            .filter(|tags| !tags.is_empty())
            .map_or_else(|| "-".to_string(), |tags| tags.join(", "));
        let remote_body = note.conflict_markdown.as_deref().unwrap_or("");
        output.push_str(&format!(
            "\n--- Remote version ---\nTitle   {remote_title}\nTags    {remote_tags}\n\n{remote_body}\n"
        ));
    }
    output
}

pub fn note_attachments(attachments: &[NoteAttachment]) -> String {
    if attachments.is_empty() {
        return "No attachments.\n".to_string();
    }
    let rows: Vec<[String; 5]> = attachments
        .iter()
        .map(|item| {
            [
                item.id.clone(),
                item.kind.clone(),
                size(item.size),
                item.sync_state.clone(),
                item.file_name.clone(),
            ]
        })
        .collect();
    table(&["ID", "KIND", "SIZE", "STATUS", "NAME"], &rows)
}

pub fn notes_sync(outcome: &NotesSyncOutcome) -> String {
    format!(
        "Status    {}\nPushed    {} notes, {} tags, {} attachments\nPulled    {} notes, {} tags\nConflicts {}\n",
        outcome.status,
        outcome.pushed_notes,
        outcome.pushed_tags,
        outcome.pushed_attachments,
        outcome.pulled_notes,
        outcome.pulled_tags,
        outcome.conflicts
    )
}

pub fn notes_storage(info: &NotesStorageInfo) -> String {
    format!(
        "Used        {} / {} ({} remaining)\nAttachments {}\nMarkdown    {}\nLimits      {} per attachment, {} per note\n",
        size(info.used_bytes),
        size(info.limit_bytes),
        size(info.remaining_bytes),
        size(info.attachment_bytes),
        size(info.markdown_bytes),
        size(info.max_attachment_bytes),
        size(info.max_markdown_bytes),
    )
}

pub fn note_tags(tags: &[NoteTag]) -> String {
    if tags.is_empty() {
        return "No tags.\n".to_string();
    }
    let rows: Vec<[String; 2]> = tags
        .iter()
        .map(|tag| [tag.name.clone(), tag.id.clone()])
        .collect();
    table(&["NAME", "ID"], &rows)
}

pub fn update_info(info: &UpdateInfo) -> String {
    if !info.available {
        return format!("Up to date ({}).\n", info.current_version);
    }
    let Some(latest) = &info.latest else {
        return format!("Update available (current {}).\n", info.current_version);
    };
    let mut lines = vec![
        format!("Update available: {} -> {}", info.current_version, latest.version),
        format!("Published: {}", latest.published_at),
        format!("Automatic install: {}", if latest.automatic_install { "yes" } else { "no" }),
    ];
    if !latest.automatic_install {
        if let Some(asset) = latest.assets.first() {
            lines.push(format!("Download: {}", asset.download_url));
        }
    }
    let notes: Vec<&str> = latest.release_notes.lines().take(20).collect();
    if !notes.is_empty() {
        lines.push(String::new());
        lines.extend(notes.into_iter().map(str::to_string));
    }
    lines.push(String::new());
    lines.join("\n")
}

pub fn settings(settings: &Settings) -> String {
    let rows: Vec<[String; 2]> = vec![
        ["serverUrl".into(), settings.server_url.clone()],
        ["autoStart".into(), settings.auto_start.to_string()],
        ["startMinimized".into(), settings.start_minimized.to_string()],
        ["downloadPath".into(), settings.download_path.clone()],
        ["autoAcceptFileOffers".into(), settings.auto_accept_file_offers.to_string()],
        ["developerEnabled".into(), settings.developer_enabled.to_string()],
        ["recordTraffic".into(), settings.record_traffic.to_string()],
        ["language".into(), settings.language.clone()],
        ["cliControlEnabled (read-only)".into(), settings.cli_control_enabled.to_string()],
        ["cliControlAllowBrowser (read-only)".into(), settings.cli_control_allow_browser.to_string()],
        ["cliControlAllowRemote (read-only)".into(), settings.cli_control_allow_remote.to_string()],
    ];
    table(&["KEY", "VALUE"], &rows)
}

pub fn pairing_candidates(candidates: &[PairingCandidate]) -> String {
    if candidates.is_empty() {
        return "No pairing candidates found.\n".to_string();
    }
    let rows: Vec<[String; 5]> = candidates
        .iter()
        .map(|candidate| {
            [
                candidate.name.clone(),
                candidate.device_type.clone(),
                format!("{}:{}", candidate.ip, candidate.port),
                candidate.state.clone(),
                candidate.device_id.clone(),
            ]
        })
        .collect();
    table(&["NAME", "TYPE", "ADDRESS", "STATE", "ID"], &rows)
}

pub fn pairing_requests(requests: &[PairingRequest]) -> String {
    if requests.is_empty() {
        return "No pairing requests are waiting.\n".to_string();
    }
    let rows: Vec<[String; 5]> = requests
        .iter()
        .map(|request| {
            [
                request.request_id.clone(),
                request.name.clone(),
                request.code.clone(),
                request.reason.clone(),
                if request.initiated_locally { "local" } else { "remote" }.to_string(),
            ]
        })
        .collect();
    table(&["REQUEST ID", "DEVICE", "CODE", "REASON", "ORIGIN"], &rows)
}

/// One-line progress for `--wait`, written over itself on a terminal.
pub fn progress(transfer: &Transfer) -> String {
    format!("{}  {}", transfer_name(transfer), transfer_status(transfer))
}

fn transfer_name(transfer: &Transfer) -> String {
    if transfer.item_count > 1 {
        format!("{} (+{} more)", transfer.name, transfer.item_count - 1)
    } else {
        transfer.name.clone()
    }
}

/// Active transfers show how far they are.
fn transfer_status(transfer: &Transfer) -> String {
    if colink_control::is_terminal_transfer_status(&transfer.status) || transfer.size <= 0 {
        return transfer.status.clone();
    }
    let percent = (transfer.transferred_bytes.clamp(0, transfer.size) * 100) / transfer.size;
    format!("{} {percent}%", transfer.status)
}

fn items(bytes: i64, item_count: i64, file_count: i64, dir_count: i64) -> String {
    if item_count <= 1 && dir_count == 0 {
        return size(bytes);
    }
    format!("{} ({file_count} files, {dir_count} folders)", size(bytes))
}

fn device_label(name: Option<&str>, id: &str) -> String {
    name.map_or_else(|| id.to_string(), str::to_string)
}

fn direction(direction: &str) -> &str {
    match direction {
        "inbound" => "in",
        "outbound" => "out",
        other => other,
    }
}

fn one_line(text: &str) -> String {
    text.lines().collect::<Vec<_>>().join(" ⏎ ")
}

pub fn size(bytes: i64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in UNITS {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    format!("{value:.1} {unit}")
}

/// Local time of a Unix-millisecond timestamp.
pub fn time(millis: i64) -> String {
    match Local.timestamp_millis_opt(millis).single() {
        Some(time) => time.format("%Y-%m-%d %H:%M:%S").to_string(),
        None => millis.to_string(),
    }
}

/// Left-aligned columns padded by display width, so CJK names line up.
pub fn table<const N: usize>(header: &[&str; N], rows: &[[String; N]]) -> String {
    let mut widths = header.map(UnicodeWidthStr::width);
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.width());
        }
    }
    let mut output = String::new();
    let mut push_row = |cells: [&str; N]| {
        let mut line = String::new();
        for (index, cell) in cells.iter().enumerate() {
            line.push_str(cell);
            if index + 1 < N {
                line.push_str(&" ".repeat(widths[index] - cell.width() + 2));
            }
        }
        output.push_str(line.trim_end());
        output.push('\n');
    };
    push_row(*header);
    for row in rows {
        push_row(row.each_ref().map(String::as_str));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use colink_control::{Account, AppInfo, CloudInfo, LocalDevice};

    fn device(name: &str, online: bool, route: Option<&str>) -> Device {
        Device {
            id: format!("id-{name}"),
            name: name.to_string(),
            device_type: "android".to_string(),
            online,
            active_route: route.map(str::to_string),
            lan_available: route == Some("lan"),
            cloud_available: true,
            last_seen: None,
            verified: true,
        }
    }

    #[test]
    fn devices_table_aligns_wide_characters() {
        let output = devices(&[device("小米手机", true, Some("lan")), device("Pad", false, None)]);
        assert_eq!(
            output,
            "NAME      TYPE     STATUS   ROUTE  ID\n\
             小米手机  android  online   lan    id-小米手机\n\
             Pad       android  offline  -      id-Pad\n"
        );
    }

    #[test]
    fn empty_lists_say_so() {
        assert_eq!(devices(&[]), "No devices.\n");
        assert_eq!(messages(&[]), "No messages.\n");
        assert_eq!(transfers(&[]), "No transfers.\n");
        assert_eq!(offers(&[]), "No file offers are waiting.\n");
    }

    fn status_result(account: Option<&str>, connected: bool, last_error: Option<&str>) -> StatusResult {
        StatusResult {
            app: AppInfo { version: "1.2.3".into(), variant: BuildVariant::Debug, pid: 42 },
            account: account.map(|name| Account { user_id: "u1".into(), username: name.into() }),
            device: Some(LocalDevice { id: "d1".into(), name: "Desk".into(), device_type: "windows".into() }),
            cloud: CloudInfo {
                state: if connected { "connected" } else { "disconnected" }.into(),
                connected,
                last_error: last_error.map(str::to_string),
            },
        }
    }

    #[test]
    fn status_text_lists_each_part() {
        assert_eq!(
            status(&status_result(Some("alice"), true, None)),
            "CoLink Desktop 1.2.3 (debug build, pid 42)\nAccount  alice\nDevice   Desk (windows, d1)\nCloud    connected\n"
        );
        let signed_out = status(&status_result(None, false, Some("timeout")));
        assert!(signed_out.contains("Account  not signed in\n"));
        assert!(signed_out.contains("Cloud    disconnected (timeout)\n"));
    }

    pub(crate) fn sample_transfer(status: &str, transferred: i64) -> Transfer {
        Transfer {
            id: "f1".into(),
            device_id: "d1".into(),
            device_name: Some("MacBook".into()),
            direction: "outbound".into(),
            name: "report.pdf".into(),
            size: 2048,
            transferred_bytes: transferred,
            status: status.into(),
            route: "lan".into(),
            error: None,
            path: None,
            item_count: 1,
            file_count: 1,
            dir_count: 0,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn transfer_status_shows_progress_only_while_active() {
        assert_eq!(transfer_status(&sample_transfer("transferring", 512)), "transferring 25%");
        assert_eq!(transfer_status(&sample_transfer("completed", 2048)), "completed");
        assert_eq!(transfer_status(&sample_transfer("failed", 512)), "failed");
        assert_eq!(transfer_status(&sample_transfer("sending", 9999)), "sending 100%");
    }

    #[test]
    fn several_items_show_the_rest_as_a_count() {
        let mut transfer = sample_transfer("completed", 2048);
        transfer.item_count = 3;
        transfer.file_count = 5;
        transfer.dir_count = 1;
        assert_eq!(transfer_name(&transfer), "report.pdf (+2 more)");
        assert_eq!(items(2048, 3, 5, 1), "2.0 KiB (5 files, 1 folders)");
        assert_eq!(items(10, 1, 1, 0), "10 B");
    }

    #[test]
    fn transfer_details_include_error_and_path_when_present() {
        let mut transfer = sample_transfer("failed", 0);
        transfer.error = Some("对方拒绝".into());
        let text = super::transfer(&transfer);
        assert!(text.contains("Device     MacBook (d1)\n"), "{text}");
        assert!(text.contains("Error      对方拒绝\n"));
        assert!(!text.contains("Saved to"));
    }

    #[test]
    fn messages_keep_one_row_per_message() {
        let message = Message {
            id: "m1".into(),
            device_id: "d1".into(),
            device_name: None,
            direction: "inbound".into(),
            text: "第一行\n第二行".into(),
            route: "lan".into(),
            created_at: 0,
            delivered_at: None,
        };
        let text = messages(&[message]);
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("d1      in   第一行 ⏎ 第二行"), "{text}");
    }

    #[test]
    fn sizes_use_binary_units() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1536), "1.5 KiB");
        assert_eq!(size(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(size(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    #[test]
    fn fs_ls_marks_directories_and_flags() {
        let listing = FsListing {
            path: "/tmp".into(),
            entries: vec![
                FsEntry {
                    name: "docs".into(),
                    kind: "directory".into(),
                    size: None,
                    modified: None,
                    created: None,
                    readonly: true,
                    hidden: true,
                },
                FsEntry {
                    name: "a.txt".into(),
                    kind: "file".into(),
                    size: Some(12),
                    modified: None,
                    created: None,
                    readonly: false,
                    hidden: false,
                },
            ],
            total: 2,
            offset: 0,
            has_more: false,
        };
        let text = fs_listing(&listing);
        assert!(text.contains("directory (hidden, readonly)"), "{text}");
        assert!(text.contains("docs/\n"), "{text}");
        assert!(text.contains("a.txt\n"), "{text}");
    }

    #[test]
    fn note_show_prints_markdown_verbatim() {
        let markdown = "第一行\n\n第二行\n\n# 标题";
        let sample = Note {
            id: "n1".into(),
            title: "测试笔记".into(),
            markdown: markdown.into(),
            tags: vec!["work".into(), "daily".into()],
            attachment_count: 0,
            revision: 1,
            sync_state: "synced".into(),
            conflict: false,
            conflict_title: None,
            conflict_markdown: None,
            conflict_tags: None,
            created_at: 0,
            updated_at: 0,
        };
        let text = note(&sample);
        assert!(text.starts_with("Title   测试笔记\nTags    work, daily\nStatus  synced\n\n"), "{text}");
        assert!(text.ends_with(&format!("\n\n{markdown}\n")), "{text}");
    }

    #[test]
    fn note_show_prints_remote_version_on_conflict() {
        let sample = Note {
            id: "n1".into(),
            title: "Local Title".into(),
            markdown: "local body".into(),
            tags: vec!["a".into()],
            attachment_count: 0,
            revision: 2,
            sync_state: "conflict".into(),
            conflict: true,
            conflict_title: Some("Remote Title".into()),
            conflict_markdown: Some("remote body".into()),
            conflict_tags: Some(vec!["b".into()]),
            created_at: 0,
            updated_at: 0,
        };
        let text = note(&sample);
        assert!(text.contains("--- Remote version ---"), "{text}");
        assert!(text.contains("Title   Remote Title\nTags    b\n\nremote body\n"), "{text}");
    }

    #[test]
    fn notes_table_shows_conflict_status() {
        let text = notes(&[NoteSummary {
            id: "n1".into(),
            title: "Title".into(),
            tags: vec![],
            sync_state: "conflict".into(),
            conflict: true,
            created_at: 0,
            updated_at: 0,
        }]);
        assert!(text.contains("conflict"), "{text}");
    }

    #[test]
    fn settings_table_marks_readonly_keys() {
        let output = settings(&Settings {
            server_url: "https://example.com".into(),
            auto_start: false,
            start_minimized: false,
            download_path: "/tmp".into(),
            auto_accept_file_offers: false,
            developer_enabled: false,
            record_traffic: true,
            language: "en".into(),
            cli_control_enabled: true,
            cli_control_allow_browser: false,
            cli_control_allow_remote: false,
        });
        assert!(output.contains("cliControlEnabled (read-only)"), "{output}");
        assert!(output.contains("cliControlAllowBrowser (read-only)"), "{output}");
        assert!(output.contains("cliControlAllowRemote (read-only)"), "{output}");
    }
}
