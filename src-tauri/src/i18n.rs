#[derive(Clone, Copy)]
pub enum TextKey {
    TrayOpen,
    TraySettings,
    TrayQuit,
    TrayCloud,
    TrayReachableDevices,
    TrayLan,
    TrayNoReachableDevices,
    TrayViewAllDevices,
    CloudConnected,
    CloudConnecting,
    CloudReconnecting,
    CloudDisconnected,
    MessageEmpty,
    MessageTooLong,
    MessageFromTitle,
    PairingRequestTitle,
    PairingRequestBody,
    DeviceNameEmpty,
    CannotDeleteLocalDevice,
    DownloadPathEmpty,
    DownloadPathMustBeAbsolute,
    SettingsNotInitialized,
    NotLoggedIn,
    SelectFiles,
    FileNotFound,
    InvalidFileName,
    FileReceiveTitle,
    FileReceiveStarted,
    FileReceiveCompleteTitle,
    FileSaved,
    FileReceiveFailedTitle,
    FileChecksumFailed,
    FileReceivePartial,
    FileReceiveFailed,
    TransferSelectionEmpty,
    TransferSelectionTooLarge,
    TransferSelectionUnreadable,
    TransferSelectionConflict,
    DownloadPathNotDirectory,
    DownloadPathNotWritable,
    TransferUserCancelled,
    TransferUserRejected,
    TransferChecksumMismatch,
    TransferStorageFull,
    TransferGeneric,
    TransferItems,
    TransferUnsupportedSelection,
    TransferForcedRouteUnavailable,
    TransferDirectoryUnsupported,
    TransferRelayInactive,
    TransferConnectionClosed,
    TransferSizeMismatch,
    TransferHttpsIncomplete,
    TransferOfferExpired,
    TransferLanFailed,
    TransferRouteMismatch,
    DeviceNotConnected,
    PairingRequestMissing,
    PairingRequestEnded,
    LanDeviceNotFound,
    LanDeviceAddressInvalid,
    LanPeerNotConnected,
    LanPeerUnavailable,
    CloudNotConnected,
    CloudUnavailable,
}

pub fn default_language_code() -> String {
    resolve_language(None).to_string()
}

pub fn resolve_language(selected: Option<&str>) -> &'static str {
    selected
        .and_then(normalize_locale)
        .or_else(system_language)
        .unwrap_or("en")
}

pub fn text(language: &str, key: TextKey) -> &'static str {
    let language = resolve_language(Some(language));
    match language {
        "zh-CN" => text_zh_cn(key),
        "zh-TW" => text_zh_tw(key),
        "ja" => text_ja(key),
        "ko" => text_ko(key),
        "es" => text_es(key),
        "de" => text_de(key),
        "ru" => text_ru(key),
        _ => text_en(key),
    }
}

pub fn message(language: &str, key: TextKey, args: &[(&str, String)]) -> String {
    let mut value = text(language, key).to_string();
    for (key, replacement) in args {
        value = value.replace(&format!("{{{key}}}"), replacement);
    }
    value
}

pub fn cloud_state(language: &str, state: &str) -> &'static str {
    match state {
        "connected" => text(language, TextKey::CloudConnected),
        "connecting" => text(language, TextKey::CloudConnecting),
        "reconnecting" => text(language, TextKey::CloudReconnecting),
        _ => text(language, TextKey::CloudDisconnected),
    }
}

fn system_language() -> Option<&'static str> {
    sys_locale::get_locale()
        .as_deref()
        .and_then(normalize_locale)
}

pub(crate) fn normalize_locale(raw: &str) -> Option<&'static str> {
    let value = raw.trim().replace('_', "-").to_ascii_lowercase();
    if value.is_empty() {
        return None;
    }

    if value == "zh" || value.starts_with("zh-cn") || value.starts_with("zh-hans") {
        return Some("zh-CN");
    }
    if value.starts_with("zh-tw")
        || value.starts_with("zh-hk")
        || value.starts_with("zh-mo")
        || value.starts_with("zh-hant")
    {
        return Some("zh-TW");
    }
    if value.starts_with("en") {
        return Some("en");
    }
    if value.starts_with("ja") {
        return Some("ja");
    }
    if value.starts_with("ko") {
        return Some("ko");
    }
    if value.starts_with("es") {
        return Some("es");
    }
    if value.starts_with("de") {
        return Some("de");
    }
    if value.starts_with("ru") {
        return Some("ru");
    }
    None
}

fn text_en(key: TextKey) -> &'static str {
    match key {
        TextKey::TrayOpen => "Open",
        TextKey::TraySettings => "Settings",
        TextKey::TrayQuit => "Quit",
        TextKey::TrayCloud => "Cloud",
        TextKey::TrayReachableDevices => "Reachable devices",
        TextKey::TrayLan => "LAN",
        TextKey::TrayNoReachableDevices => "No reachable devices",
        TextKey::TrayViewAllDevices => "View all devices...",
        TextKey::CloudConnected => "Connected",
        TextKey::CloudConnecting => "Connecting",
        TextKey::CloudReconnecting => "Reconnecting",
        TextKey::CloudDisconnected => "Disconnected",
        TextKey::MessageEmpty => "Message cannot be empty",
        TextKey::MessageTooLong => "Message cannot exceed 10000 characters",
        TextKey::MessageFromTitle => "Message from {name}",
        TextKey::PairingRequestTitle => "LAN pairing request",
        TextKey::PairingRequestBody => "{name} wants to pair. Code: {code}",
        TextKey::DeviceNameEmpty => "Device name cannot be empty",
        TextKey::CannotDeleteLocalDevice => "The local device cannot be deleted here",
        TextKey::DownloadPathEmpty => "File receiving path cannot be empty",
        TextKey::DownloadPathMustBeAbsolute => "File receiving path must be an absolute path",
        TextKey::SettingsNotInitialized => "Local settings are not initialized",
        TextKey::NotLoggedIn => "Not logged in",
        TextKey::SelectFiles => "Select files",
        TextKey::FileNotFound => "File does not exist: {path}",
        TextKey::InvalidFileName => "Invalid file name",
        TextKey::FileReceiveTitle => "File receiving",
        TextKey::FileReceiveStarted => "Receiving {file}",
        TextKey::FileReceiveCompleteTitle => "File received",
        TextKey::FileSaved => "Saved {file}",
        TextKey::FileReceiveFailedTitle => "File receive failed",
        TextKey::FileChecksumFailed => "{file} checksum verification failed",
        TextKey::FileReceivePartial => "Some items in {file} could not be received",
        TextKey::FileReceiveFailed => "{file} could not be received",
        TextKey::TransferSelectionEmpty => "There is nothing transferable in the selection",
        TextKey::TransferSelectionTooLarge => "The selection is too large to transfer",
        TextKey::TransferSelectionUnreadable => "Some selected items cannot be read",
        TextKey::TransferSelectionConflict => "Selected items have conflicting names",
        TextKey::DownloadPathNotDirectory => "File receiving path is not a folder",
        TextKey::DownloadPathNotWritable => "File receiving path is not writable",
        TextKey::TransferUserCancelled => "Transfer cancelled",
        TextKey::TransferUserRejected => "Recipient rejected the transfer",
        TextKey::TransferChecksumMismatch => "File checksum verification failed",
        TextKey::TransferStorageFull => "Storage full at destination",
        TextKey::TransferGeneric => "Transfer failed",
        TextKey::TransferItems => "Multiple items",
        TextKey::TransferForcedRouteUnavailable => "No transfer route is available under the current routing policy",
        TextKey::TransferUnsupportedSelection => {
            "The selected content cannot be transferred to this device"
        }
        TextKey::TransferDirectoryUnsupported => {
            "The remote device does not support directory transfer"
        }
        TextKey::TransferRelayInactive => "Transfer timed out due to inactivity",
        TextKey::TransferConnectionClosed => "Connection closed",
        TextKey::TransferSizeMismatch => "File size mismatch",
        TextKey::TransferHttpsIncomplete => "HTTPS transfer did not complete",
        TextKey::TransferOfferExpired => "Transfer offer expired",
        TextKey::TransferLanFailed => "LAN connection failed",
        TextKey::TransferRouteMismatch => "Control plane route mismatch",
        TextKey::DeviceNotConnected => "Device is not connected",
        TextKey::PairingRequestMissing => "Pairing request does not exist or has expired",
        TextKey::PairingRequestEnded => "Pairing request has ended",
        TextKey::LanDeviceNotFound => "LAN device was not found",
        TextKey::LanDeviceAddressInvalid => "Invalid LAN device address",
        TextKey::LanPeerNotConnected => "LAN peer is not connected",
        TextKey::LanPeerUnavailable => "LAN peer is unavailable",
        TextKey::CloudNotConnected => "Cloud connection is not established",
        TextKey::CloudUnavailable => "Cloud connection is unavailable",
    }
}

fn text_zh_cn(key: TextKey) -> &'static str {
    match key {
        TextKey::TrayOpen => "打开",
        TextKey::TraySettings => "设置",
        TextKey::TrayQuit => "退出",
        TextKey::TrayCloud => "云端",
        TextKey::TrayReachableDevices => "可达设备",
        TextKey::TrayLan => "局域网",
        TextKey::TrayNoReachableDevices => "暂无可达设备",
        TextKey::TrayViewAllDevices => "查看全部设备...",
        TextKey::CloudConnected => "已连接",
        TextKey::CloudConnecting => "连接中",
        TextKey::CloudReconnecting => "重连中",
        TextKey::CloudDisconnected => "未连接",
        TextKey::MessageEmpty => "消息不能为空",
        TextKey::MessageTooLong => "消息长度不能超过 10000",
        TextKey::MessageFromTitle => "来自 {name} 的消息",
        TextKey::PairingRequestTitle => "LAN 配对请求",
        TextKey::PairingRequestBody => "{name} 请求配对。配对码: {code}",
        TextKey::DeviceNameEmpty => "设备名称不能为空",
        TextKey::CannotDeleteLocalDevice => "本机设备不能在这里删除",
        TextKey::DownloadPathEmpty => "文件接收路径不能为空",
        TextKey::DownloadPathMustBeAbsolute => "文件接收路径必须是绝对路径",
        TextKey::SettingsNotInitialized => "本地设置未初始化",
        TextKey::NotLoggedIn => "尚未登录",
        TextKey::SelectFiles => "请选择文件",
        TextKey::FileNotFound => "文件不存在: {path}",
        TextKey::InvalidFileName => "文件名不合法",
        TextKey::FileReceiveTitle => "文件接收",
        TextKey::FileReceiveStarted => "开始接收 {file}",
        TextKey::FileReceiveCompleteTitle => "文件接收完成",
        TextKey::FileSaved => "已保存 {file}",
        TextKey::FileReceiveFailedTitle => "文件接收失败",
        TextKey::FileChecksumFailed => "{file} 校验失败",
        TextKey::FileReceivePartial => "{file} 中有部分项目未能接收",
        TextKey::FileReceiveFailed => "{file} 接收失败",
        TextKey::TransferSelectionEmpty => "所选内容中没有可传输的项目",
        TextKey::TransferSelectionTooLarge => "所选内容过大，无法传输",
        TextKey::TransferSelectionUnreadable => "部分所选项目无法读取",
        TextKey::TransferSelectionConflict => "所选项目存在重名",
        TextKey::DownloadPathNotDirectory => "文件接收路径不是文件夹",
        TextKey::DownloadPathNotWritable => "文件接收路径不可写入",
        TextKey::TransferUserCancelled => "传输已取消",
        TextKey::TransferUserRejected => "接收方拒绝了文件传输",
        TextKey::TransferChecksumMismatch => "文件校验失败",
        TextKey::TransferStorageFull => "接收方存储空间不足",
        TextKey::TransferGeneric => "传输失败",
        TextKey::TransferItems => "多个项目",
        TextKey::TransferForcedRouteUnavailable => "当前路由策略下没有可用的传输路由",
        TextKey::TransferUnsupportedSelection => "所选内容无法传输到此设备",
        TextKey::TransferDirectoryUnsupported => "远程设备不支持目录传输",
        TextKey::TransferRelayInactive => "传输超时，网络不活跃",
        TextKey::TransferConnectionClosed => "连接已断开",
        TextKey::TransferSizeMismatch => "文件大小不匹配",
        TextKey::TransferHttpsIncomplete => "HTTPS 传输未完成",
        TextKey::TransferOfferExpired => "传输请求已过期",
        TextKey::TransferLanFailed => "局域网连接失败",
        TextKey::TransferRouteMismatch => "控制平面路由不匹配",
        TextKey::DeviceNotConnected => "设备未连接",
        TextKey::PairingRequestMissing => "配对请求不存在或已过期",
        TextKey::PairingRequestEnded => "配对请求已结束",
        TextKey::LanDeviceNotFound => "未发现该 LAN 设备",
        TextKey::LanDeviceAddressInvalid => "LAN 设备地址无效",
        TextKey::LanPeerNotConnected => "LAN 对端未连接",
        TextKey::LanPeerUnavailable => "LAN 对端不可用",
        TextKey::CloudNotConnected => "云端连接尚未建立",
        TextKey::CloudUnavailable => "云端连接不可用",
    }
}

fn text_zh_tw(key: TextKey) -> &'static str {
    match key {
        TextKey::TrayOpen => "開啟",
        TextKey::TraySettings => "設定",
        TextKey::TrayQuit => "結束",
        TextKey::TrayCloud => "雲端",
        TextKey::TrayReachableDevices => "可達設備",
        TextKey::TrayLan => "區域網路",
        TextKey::TrayNoReachableDevices => "暫無可達設備",
        TextKey::TrayViewAllDevices => "查看所有設備...",
        TextKey::CloudConnected => "已連線",
        TextKey::CloudConnecting => "連線中",
        TextKey::CloudReconnecting => "重新連線中",
        TextKey::CloudDisconnected => "未連線",
        TextKey::MessageEmpty => "訊息不能為空",
        TextKey::MessageTooLong => "訊息長度不能超過 10000",
        TextKey::MessageFromTitle => "來自 {name} 的訊息",
        TextKey::PairingRequestTitle => "LAN 配對請求",
        TextKey::PairingRequestBody => "{name} 請求配對。配對碼: {code}",
        TextKey::DeviceNameEmpty => "設備名稱不能為空",
        TextKey::CannotDeleteLocalDevice => "不能在這裡刪除本機設備",
        TextKey::DownloadPathEmpty => "檔案接收路徑不能為空",
        TextKey::DownloadPathMustBeAbsolute => "檔案接收路徑必須是絕對路徑",
        TextKey::SettingsNotInitialized => "本機設定尚未初始化",
        TextKey::NotLoggedIn => "尚未登入",
        TextKey::SelectFiles => "請選擇檔案",
        TextKey::FileNotFound => "檔案不存在: {path}",
        TextKey::InvalidFileName => "檔案名稱無效",
        TextKey::FileReceiveTitle => "檔案接收",
        TextKey::FileReceiveStarted => "開始接收 {file}",
        TextKey::FileReceiveCompleteTitle => "檔案接收完成",
        TextKey::FileSaved => "已儲存 {file}",
        TextKey::FileReceiveFailedTitle => "檔案接收失敗",
        TextKey::FileChecksumFailed => "{file} 校驗失敗",
        TextKey::FileReceivePartial => "{file} 中有部分項目未能接收",
        TextKey::FileReceiveFailed => "{file} 接收失敗",
        TextKey::TransferSelectionEmpty => "所選內容中沒有可傳輸的項目",
        TextKey::TransferSelectionTooLarge => "所選內容過大，無法傳輸",
        TextKey::TransferSelectionUnreadable => "部分所選項目無法讀取",
        TextKey::TransferSelectionConflict => "所選項目存在重名",
        TextKey::DownloadPathNotDirectory => "檔案接收路徑不是資料夾",
        TextKey::DownloadPathNotWritable => "檔案接收路徑無法寫入",
        TextKey::TransferUserCancelled => "傳輸已取消",
        TextKey::TransferUserRejected => "接收方拒絕了檔案傳輸",
        TextKey::TransferChecksumMismatch => "檔案校驗失敗",
        TextKey::TransferStorageFull => "接收方儲存空間不足",
        TextKey::TransferGeneric => "傳輸失敗",
        TextKey::TransferItems => "多個項目",
        TextKey::TransferForcedRouteUnavailable => "目前路由策略下沒有可用的傳輸路由",
        TextKey::TransferUnsupportedSelection => "所選內容無法傳輸到此設備",
        TextKey::TransferDirectoryUnsupported => "遠端設備不支援目錄傳輸",
        TextKey::TransferRelayInactive => "傳輸逾時，網路不活躍",
        TextKey::TransferConnectionClosed => "連線已中斷",
        TextKey::TransferSizeMismatch => "檔案大小不符",
        TextKey::TransferHttpsIncomplete => "HTTPS 傳輸未完成",
        TextKey::TransferOfferExpired => "傳輸請求已過期",
        TextKey::TransferLanFailed => "區域網路連線失敗",
        TextKey::TransferRouteMismatch => "控制平面路由不符",
        TextKey::DeviceNotConnected => "設備未連線",
        TextKey::PairingRequestMissing => "配對請求不存在或已過期",
        TextKey::PairingRequestEnded => "配對請求已結束",
        TextKey::LanDeviceNotFound => "找不到該 LAN 設備",
        TextKey::LanDeviceAddressInvalid => "LAN 設備位址無效",
        TextKey::LanPeerNotConnected => "LAN 對端未連線",
        TextKey::LanPeerUnavailable => "LAN 對端不可用",
        TextKey::CloudNotConnected => "雲端連線尚未建立",
        TextKey::CloudUnavailable => "雲端連線不可用",
    }
}

fn text_ja(key: TextKey) -> &'static str {
    match key {
        TextKey::TrayOpen => "開く",
        TextKey::TraySettings => "設定",
        TextKey::TrayQuit => "終了",
        TextKey::TrayCloud => "クラウド",
        TextKey::TrayReachableDevices => "到達可能なデバイス",
        TextKey::TrayLan => "LAN",
        TextKey::TrayNoReachableDevices => "到達可能なデバイスはありません",
        TextKey::TrayViewAllDevices => "すべてのデバイスを表示...",
        TextKey::CloudConnected => "接続済み",
        TextKey::CloudConnecting => "接続中",
        TextKey::CloudReconnecting => "再接続中",
        TextKey::CloudDisconnected => "未接続",
        TextKey::MessageEmpty => "メッセージを入力してください",
        TextKey::MessageTooLong => "メッセージは10000文字以内で入力してください",
        TextKey::MessageFromTitle => "{name} からのメッセージ",
        TextKey::PairingRequestTitle => "LAN ペアリング要求",
        TextKey::PairingRequestBody => "{name} がペアリングを要求しています。コード: {code}",
        TextKey::DeviceNameEmpty => "デバイス名を入力してください",
        TextKey::CannotDeleteLocalDevice => "ローカルデバイスはここでは削除できません",
        TextKey::DownloadPathEmpty => "ファイル受信先を入力してください",
        TextKey::DownloadPathMustBeAbsolute => "ファイル受信先は絶対パスで指定してください",
        TextKey::SettingsNotInitialized => "ローカル設定が初期化されていません",
        TextKey::NotLoggedIn => "ログインしていません",
        TextKey::SelectFiles => "ファイルを選択してください",
        TextKey::FileNotFound => "ファイルが存在しません: {path}",
        TextKey::InvalidFileName => "ファイル名が無効です",
        TextKey::FileReceiveTitle => "ファイル受信",
        TextKey::FileReceiveStarted => "{file} の受信を開始しました",
        TextKey::FileReceiveCompleteTitle => "ファイル受信完了",
        TextKey::FileSaved => "{file} を保存しました",
        TextKey::FileReceiveFailedTitle => "ファイル受信に失敗しました",
        TextKey::FileChecksumFailed => "{file} のチェックサム検証に失敗しました",
        TextKey::FileReceivePartial => "{file} の一部の項目を受信できませんでした",
        TextKey::FileReceiveFailed => "{file} を受信できませんでした",
        TextKey::TransferSelectionEmpty => "選択した内容に転送できる項目がありません",
        TextKey::TransferSelectionTooLarge => "選択した内容が大きすぎて転送できません",
        TextKey::TransferSelectionUnreadable => "選択した項目の一部を読み取れません",
        TextKey::TransferSelectionConflict => "選択した項目の名前が重複しています",
        TextKey::DownloadPathNotDirectory => "ファイル受信先がフォルダーではありません",
        TextKey::DownloadPathNotWritable => "ファイル受信先に書き込めません",
        TextKey::TransferUserCancelled => "転送がキャンセルされました",
        TextKey::TransferUserRejected => "受信者が転送を拒否しました",
        TextKey::TransferChecksumMismatch => "ファイルのチェックサム検証に失敗しました",
        TextKey::TransferStorageFull => "送信先のストレージ容量が不足しています",
        TextKey::TransferGeneric => "転送に失敗しました",
        TextKey::TransferItems => "複数の項目",
        TextKey::TransferForcedRouteUnavailable => "現在のルーティング設定では利用可能な転送経路がありません",
        TextKey::TransferUnsupportedSelection => "選択した内容をこのデバイスに転送できません",
        TextKey::TransferDirectoryUnsupported => {
            "リモートデバイスはディレクトリ転送に対応していません"
        }
        TextKey::TransferRelayInactive => "非アクティブのため転送がタイムアウトしました",
        TextKey::TransferConnectionClosed => "接続が切断されました",
        TextKey::TransferSizeMismatch => "ファイルサイズが一致しません",
        TextKey::TransferHttpsIncomplete => "HTTPS 転送が完了しませんでした",
        TextKey::TransferOfferExpired => "転送リクエストの有効期限が切れました",
        TextKey::TransferLanFailed => "LAN 接続に失敗しました",
        TextKey::TransferRouteMismatch => "制御プレーンの経路が一致しません",
        TextKey::DeviceNotConnected => "デバイスが接続されていません",
        TextKey::PairingRequestMissing => "ペアリング要求が存在しないか期限切れです",
        TextKey::PairingRequestEnded => "ペアリング要求は終了しました",
        TextKey::LanDeviceNotFound => "LAN デバイスが見つかりません",
        TextKey::LanDeviceAddressInvalid => "LAN デバイスのアドレスが無効です",
        TextKey::LanPeerNotConnected => "LAN ピアが接続されていません",
        TextKey::LanPeerUnavailable => "LAN ピアを利用できません",
        TextKey::CloudNotConnected => "クラウド接続が確立されていません",
        TextKey::CloudUnavailable => "クラウド接続を利用できません",
    }
}

fn text_ko(key: TextKey) -> &'static str {
    match key {
        TextKey::TrayOpen => "열기",
        TextKey::TraySettings => "설정",
        TextKey::TrayQuit => "종료",
        TextKey::TrayCloud => "클라우드",
        TextKey::TrayReachableDevices => "연결 가능한 디바이스",
        TextKey::TrayLan => "LAN",
        TextKey::TrayNoReachableDevices => "연결 가능한 디바이스 없음",
        TextKey::TrayViewAllDevices => "모든 디바이스 보기...",
        TextKey::CloudConnected => "연결됨",
        TextKey::CloudConnecting => "연결 중",
        TextKey::CloudReconnecting => "다시 연결 중",
        TextKey::CloudDisconnected => "연결 안 됨",
        TextKey::MessageEmpty => "메시지를 입력해 주세요",
        TextKey::MessageTooLong => "메시지는 10000자를 넘을 수 없습니다",
        TextKey::MessageFromTitle => "{name}의 메시지",
        TextKey::PairingRequestTitle => "LAN 페어링 요청",
        TextKey::PairingRequestBody => "{name}에서 페어링을 요청했습니다. 코드: {code}",
        TextKey::DeviceNameEmpty => "디바이스 이름을 입력해 주세요",
        TextKey::CannotDeleteLocalDevice => "로컬 디바이스는 여기에서 삭제할 수 없습니다",
        TextKey::DownloadPathEmpty => "파일 수신 경로를 입력해 주세요",
        TextKey::DownloadPathMustBeAbsolute => "파일 수신 경로는 절대 경로여야 합니다",
        TextKey::SettingsNotInitialized => "로컬 설정이 초기화되지 않았습니다",
        TextKey::NotLoggedIn => "로그인되어 있지 않습니다",
        TextKey::SelectFiles => "파일을 선택해 주세요",
        TextKey::FileNotFound => "파일이 없습니다: {path}",
        TextKey::InvalidFileName => "파일 이름이 올바르지 않습니다",
        TextKey::FileReceiveTitle => "파일 받는 중",
        TextKey::FileReceiveStarted => "{file} 받기 시작",
        TextKey::FileReceiveCompleteTitle => "파일 받기 완료",
        TextKey::FileSaved => "{file} 저장됨",
        TextKey::FileReceiveFailedTitle => "파일 받기 실패",
        TextKey::FileChecksumFailed => "{file} 체크섬 검증 실패",
        TextKey::FileReceivePartial => "{file}의 일부 항목을 받지 못했습니다",
        TextKey::FileReceiveFailed => "{file}을(를) 받지 못했습니다",
        TextKey::TransferSelectionEmpty => "선택한 항목 중 전송할 수 있는 항목이 없습니다",
        TextKey::TransferSelectionTooLarge => "선택한 항목이 너무 커서 전송할 수 없습니다",
        TextKey::TransferSelectionUnreadable => "선택한 항목 일부를 읽을 수 없습니다",
        TextKey::TransferSelectionConflict => "선택한 항목의 이름이 중복됩니다",
        TextKey::DownloadPathNotDirectory => "파일 수신 경로가 폴더가 아닙니다",
        TextKey::DownloadPathNotWritable => "파일 수신 경로에 쓸 수 없습니다",
        TextKey::TransferUserCancelled => "전송이 취소되었습니다",
        TextKey::TransferUserRejected => "수신자가 전송을 거절했습니다",
        TextKey::TransferChecksumMismatch => "파일 체크섬 검증에 실패했습니다",
        TextKey::TransferStorageFull => "대상 기기의 저장 공간이 부족합니다",
        TextKey::TransferGeneric => "전송에 실패했습니다",
        TextKey::TransferItems => "여러 항목",
        TextKey::TransferForcedRouteUnavailable => "현재 라우팅 정책에서 사용 가능한 전송 경로가 없습니다",
        TextKey::TransferUnsupportedSelection => "선택한 항목을 이 기기로 전송할 수 없습니다",
        TextKey::TransferDirectoryUnsupported => "원격 기기가 디렉터리 전송을 지원하지 않습니다",
        TextKey::TransferRelayInactive => "활동이 없어 전송 시간이 초과되었습니다",
        TextKey::TransferConnectionClosed => "연결이 끊어졌습니다",
        TextKey::TransferSizeMismatch => "파일 크기가 일치하지 않습니다",
        TextKey::TransferHttpsIncomplete => "HTTPS 전송이 완료되지 않았습니다",
        TextKey::TransferOfferExpired => "전송 요청이 만료되었습니다",
        TextKey::TransferLanFailed => "LAN 연결에 실패했습니다",
        TextKey::TransferRouteMismatch => "제어 경로가 일치하지 않습니다",
        TextKey::DeviceNotConnected => "디바이스가 연결되어 있지 않습니다",
        TextKey::PairingRequestMissing => "페어링 요청이 없거나 만료되었습니다",
        TextKey::PairingRequestEnded => "페어링 요청이 종료되었습니다",
        TextKey::LanDeviceNotFound => "LAN 디바이스를 찾을 수 없습니다",
        TextKey::LanDeviceAddressInvalid => "LAN 디바이스 주소가 올바르지 않습니다",
        TextKey::LanPeerNotConnected => "LAN 피어가 연결되어 있지 않습니다",
        TextKey::LanPeerUnavailable => "LAN 피어를 사용할 수 없습니다",
        TextKey::CloudNotConnected => "클라우드 연결이 아직 설정되지 않았습니다",
        TextKey::CloudUnavailable => "클라우드 연결을 사용할 수 없습니다",
    }
}

fn text_es(key: TextKey) -> &'static str {
    match key {
        TextKey::TrayOpen => "Abrir",
        TextKey::TraySettings => "Ajustes",
        TextKey::TrayQuit => "Salir",
        TextKey::TrayCloud => "Nube",
        TextKey::TrayReachableDevices => "Dispositivos accesibles",
        TextKey::TrayLan => "LAN",
        TextKey::TrayNoReachableDevices => "No hay dispositivos accesibles",
        TextKey::TrayViewAllDevices => "Ver todos los dispositivos...",
        TextKey::CloudConnected => "Conectado",
        TextKey::CloudConnecting => "Conectando",
        TextKey::CloudReconnecting => "Reconectando",
        TextKey::CloudDisconnected => "Desconectado",
        TextKey::MessageEmpty => "El mensaje no puede estar vacío",
        TextKey::MessageTooLong => "El mensaje no puede superar los 10000 caracteres",
        TextKey::MessageFromTitle => "Mensaje de {name}",
        TextKey::PairingRequestTitle => "Solicitud de emparejamiento LAN",
        TextKey::PairingRequestBody => "{name} quiere emparejarse. Código: {code}",
        TextKey::DeviceNameEmpty => "El nombre del dispositivo no puede estar vacío",
        TextKey::CannotDeleteLocalDevice => "El dispositivo local no se puede eliminar aquí",
        TextKey::DownloadPathEmpty => "La ruta de recepción de archivos no puede estar vacía",
        TextKey::DownloadPathMustBeAbsolute => "La ruta de recepción de archivos debe ser absoluta",
        TextKey::SettingsNotInitialized => "Los ajustes locales no están inicializados",
        TextKey::NotLoggedIn => "No has iniciado sesión",
        TextKey::SelectFiles => "Selecciona archivos",
        TextKey::FileNotFound => "El archivo no existe: {path}",
        TextKey::InvalidFileName => "Nombre de archivo no válido",
        TextKey::FileReceiveTitle => "Recepción de archivo",
        TextKey::FileReceiveStarted => "Recibiendo {file}",
        TextKey::FileReceiveCompleteTitle => "Archivo recibido",
        TextKey::FileSaved => "{file} guardado",
        TextKey::FileReceiveFailedTitle => "Error al recibir archivo",
        TextKey::FileChecksumFailed => "La verificación de {file} falló",
        TextKey::FileReceivePartial => "No se pudieron recibir algunos elementos de {file}",
        TextKey::FileReceiveFailed => "No se pudo recibir {file}",
        TextKey::TransferSelectionEmpty => "La selección no contiene nada transferible",
        TextKey::TransferSelectionTooLarge => "La selección es demasiado grande para transferirla",
        TextKey::TransferSelectionUnreadable => "No se pueden leer algunos elementos seleccionados",
        TextKey::TransferSelectionConflict => {
            "Los elementos seleccionados tienen nombres en conflicto"
        }
        TextKey::DownloadPathNotDirectory => "La ruta de recepción de archivos no es una carpeta",
        TextKey::DownloadPathNotWritable => {
            "No se puede escribir en la ruta de recepción de archivos"
        }
        TextKey::TransferUserCancelled => "Transferencia cancelada",
        TextKey::TransferUserRejected => "El destinatario rechazó la transferencia",
        TextKey::TransferChecksumMismatch => {
            "Error al verificar la suma de comprobación del archivo"
        }
        TextKey::TransferStorageFull => "Almacenamiento lleno en el destino",
        TextKey::TransferGeneric => "Transferencia fallida",
        TextKey::TransferItems => "Varios elementos",
        TextKey::TransferForcedRouteUnavailable => "No hay ninguna ruta de transferencia disponible con la política de enrutamiento actual",
        TextKey::TransferUnsupportedSelection => {
            "El contenido seleccionado no se puede transferir a este dispositivo"
        }
        TextKey::TransferDirectoryUnsupported => {
            "El dispositivo remoto no admite la transferencia de directorios"
        }
        TextKey::TransferRelayInactive => "Tiempo de transferencia agotado por inactividad",
        TextKey::TransferConnectionClosed => "Conexión cerrada",
        TextKey::TransferSizeMismatch => "El tamaño del archivo no coincide",
        TextKey::TransferHttpsIncomplete => "La transferencia HTTPS no se completó",
        TextKey::TransferOfferExpired => "La oferta de transferencia expiró",
        TextKey::TransferLanFailed => "Falló la conexión LAN",
        TextKey::TransferRouteMismatch => "La ruta del plano de control no coincide",
        TextKey::DeviceNotConnected => "El dispositivo no está conectado",
        TextKey::PairingRequestMissing => "La solicitud de emparejamiento no existe o expiró",
        TextKey::PairingRequestEnded => "La solicitud de emparejamiento finalizó",
        TextKey::LanDeviceNotFound => "No se encontró el dispositivo LAN",
        TextKey::LanDeviceAddressInvalid => "Dirección de dispositivo LAN no válida",
        TextKey::LanPeerNotConnected => "El par LAN no está conectado",
        TextKey::LanPeerUnavailable => "El par LAN no está disponible",
        TextKey::CloudNotConnected => "La conexión en la nube no está establecida",
        TextKey::CloudUnavailable => "La conexión en la nube no está disponible",
    }
}

fn text_de(key: TextKey) -> &'static str {
    match key {
        TextKey::TrayOpen => "Öffnen",
        TextKey::TraySettings => "Einstellungen",
        TextKey::TrayQuit => "Beenden",
        TextKey::TrayCloud => "Cloud",
        TextKey::TrayReachableDevices => "Erreichbare Geräte",
        TextKey::TrayLan => "LAN",
        TextKey::TrayNoReachableDevices => "Keine erreichbaren Geräte",
        TextKey::TrayViewAllDevices => "Alle Geräte anzeigen...",
        TextKey::CloudConnected => "Verbunden",
        TextKey::CloudConnecting => "Verbinden",
        TextKey::CloudReconnecting => "Wiederverbinden",
        TextKey::CloudDisconnected => "Getrennt",
        TextKey::MessageEmpty => "Nachricht darf nicht leer sein",
        TextKey::MessageTooLong => "Nachricht darf 10000 Zeichen nicht überschreiten",
        TextKey::MessageFromTitle => "Nachricht von {name}",
        TextKey::PairingRequestTitle => "LAN-Kopplungsanfrage",
        TextKey::PairingRequestBody => "{name} möchte koppeln. Code: {code}",
        TextKey::DeviceNameEmpty => "Gerätename darf nicht leer sein",
        TextKey::CannotDeleteLocalDevice => "Das lokale Gerät kann hier nicht gelöscht werden",
        TextKey::DownloadPathEmpty => "Dateiempfangspfad darf nicht leer sein",
        TextKey::DownloadPathMustBeAbsolute => "Dateiempfangspfad muss absolut sein",
        TextKey::SettingsNotInitialized => "Lokale Einstellungen sind nicht initialisiert",
        TextKey::NotLoggedIn => "Nicht angemeldet",
        TextKey::SelectFiles => "Dateien auswählen",
        TextKey::FileNotFound => "Datei existiert nicht: {path}",
        TextKey::InvalidFileName => "Ungültiger Dateiname",
        TextKey::FileReceiveTitle => "Dateiempfang",
        TextKey::FileReceiveStarted => "{file} wird empfangen",
        TextKey::FileReceiveCompleteTitle => "Datei empfangen",
        TextKey::FileSaved => "{file} gespeichert",
        TextKey::FileReceiveFailedTitle => "Dateiempfang fehlgeschlagen",
        TextKey::FileChecksumFailed => "Prüfsummenprüfung für {file} fehlgeschlagen",
        TextKey::FileReceivePartial => "Einige Elemente von {file} konnten nicht empfangen werden",
        TextKey::FileReceiveFailed => "{file} konnte nicht empfangen werden",
        TextKey::TransferSelectionEmpty => "Die Auswahl enthält nichts Übertragbares",
        TextKey::TransferSelectionTooLarge => "Die Auswahl ist zu groß für eine Übertragung",
        TextKey::TransferSelectionUnreadable => {
            "Einige ausgewählte Elemente können nicht gelesen werden"
        }
        TextKey::TransferSelectionConflict => "Ausgewählte Elemente haben widersprüchliche Namen",
        TextKey::DownloadPathNotDirectory => "Dateiempfangspfad ist kein Ordner",
        TextKey::DownloadPathNotWritable => "Dateiempfangspfad ist nicht beschreibbar",
        TextKey::TransferUserCancelled => "Übertragung abgebrochen",
        TextKey::TransferUserRejected => "Empfänger hat die Übertragung abgelehnt",
        TextKey::TransferChecksumMismatch => "Dateiprüfsummenprüfung fehlgeschlagen",
        TextKey::TransferStorageFull => "Speicherplatz am Zielort voll",
        TextKey::TransferGeneric => "Übertragung fehlgeschlagen",
        TextKey::TransferItems => "Mehrere Elemente",
        TextKey::TransferForcedRouteUnavailable => "Unter der aktuellen Routingrichtlinie ist kein Übertragungsweg verfügbar",
        TextKey::TransferUnsupportedSelection => {
            "Die ausgewählten Inhalte können nicht an dieses Gerät übertragen werden"
        }
        TextKey::TransferDirectoryUnsupported => {
            "Das entfernte Gerät unterstützt keine Verzeichnisübertragung"
        }
        TextKey::TransferRelayInactive => {
            "Zeitüberschreitung bei der Übertragung wegen Inaktivität"
        }
        TextKey::TransferConnectionClosed => "Verbindung geschlossen",
        TextKey::TransferSizeMismatch => "Dateigröße stimmt nicht überein",
        TextKey::TransferHttpsIncomplete => "HTTPS-Übertragung wurde nicht abgeschlossen",
        TextKey::TransferOfferExpired => "Dateiangebot ist abgelaufen",
        TextKey::TransferLanFailed => "LAN-Verbindung fehlgeschlagen",
        TextKey::TransferRouteMismatch => "Steuerungspfad stimmt nicht überein",
        TextKey::DeviceNotConnected => "Gerät ist nicht verbunden",
        TextKey::PairingRequestMissing => "Kopplungsanfrage existiert nicht oder ist abgelaufen",
        TextKey::PairingRequestEnded => "Kopplungsanfrage wurde beendet",
        TextKey::LanDeviceNotFound => "LAN-Gerät wurde nicht gefunden",
        TextKey::LanDeviceAddressInvalid => "Ungültige LAN-Geräteadresse",
        TextKey::LanPeerNotConnected => "LAN-Peer ist nicht verbunden",
        TextKey::LanPeerUnavailable => "LAN-Peer ist nicht verfügbar",
        TextKey::CloudNotConnected => "Cloud-Verbindung ist nicht hergestellt",
        TextKey::CloudUnavailable => "Cloud-Verbindung ist nicht verfügbar",
    }
}

fn text_ru(key: TextKey) -> &'static str {
    match key {
        TextKey::TrayOpen => "Открыть",
        TextKey::TraySettings => "Настройки",
        TextKey::TrayQuit => "Выйти",
        TextKey::TrayCloud => "Облако",
        TextKey::TrayReachableDevices => "Доступные устройства",
        TextKey::TrayLan => "LAN",
        TextKey::TrayNoReachableDevices => "Нет доступных устройств",
        TextKey::TrayViewAllDevices => "Показать все устройства...",
        TextKey::CloudConnected => "Подключено",
        TextKey::CloudConnecting => "Подключение",
        TextKey::CloudReconnecting => "Повторное подключение",
        TextKey::CloudDisconnected => "Отключено",
        TextKey::MessageEmpty => "Сообщение не может быть пустым",
        TextKey::MessageTooLong => "Сообщение не может превышать 10000 символов",
        TextKey::MessageFromTitle => "Сообщение от {name}",
        TextKey::PairingRequestTitle => "Запрос сопряжения LAN",
        TextKey::PairingRequestBody => "{name} хочет выполнить сопряжение. Код: {code}",
        TextKey::DeviceNameEmpty => "Имя устройства не может быть пустым",
        TextKey::CannotDeleteLocalDevice => "Локальное устройство нельзя удалить здесь",
        TextKey::DownloadPathEmpty => "Путь для получения файлов не может быть пустым",
        TextKey::DownloadPathMustBeAbsolute => "Путь для получения файлов должен быть абсолютным",
        TextKey::SettingsNotInitialized => "Локальные настройки не инициализированы",
        TextKey::NotLoggedIn => "Вход не выполнен",
        TextKey::SelectFiles => "Выберите файлы",
        TextKey::FileNotFound => "Файл не существует: {path}",
        TextKey::InvalidFileName => "Недопустимое имя файла",
        TextKey::FileReceiveTitle => "Получение файла",
        TextKey::FileReceiveStarted => "Получение {file}",
        TextKey::FileReceiveCompleteTitle => "Файл получен",
        TextKey::FileSaved => "{file} сохранен",
        TextKey::FileReceiveFailedTitle => "Не удалось получить файл",
        TextKey::FileChecksumFailed => "Проверка контрольной суммы {file} не удалась",
        TextKey::FileReceivePartial => "Не удалось получить некоторые элементы {file}",
        TextKey::FileReceiveFailed => "Не удалось получить {file}",
        TextKey::TransferSelectionEmpty => "В выбранном нет данных для передачи",
        TextKey::TransferSelectionTooLarge => "Выбранные данные слишком велики для передачи",
        TextKey::TransferSelectionUnreadable => "Не удается прочитать некоторые выбранные элементы",
        TextKey::TransferSelectionConflict => "У выбранных элементов конфликтующие имена",
        TextKey::DownloadPathNotDirectory => "Путь для получения файлов не является папкой",
        TextKey::DownloadPathNotWritable => "Нет доступа на запись в путь для получения файлов",
        TextKey::TransferUserCancelled => "Передача отменена",
        TextKey::TransferUserRejected => "Получатель отклонил передачу",
        TextKey::TransferChecksumMismatch => "Не удалось проверить контрольную сумму файла",
        TextKey::TransferStorageFull => "Недостаточно места на целевом устройстве",
        TextKey::TransferGeneric => "Не удалось выполнить передачу",
        TextKey::TransferItems => "Несколько элементов",
        TextKey::TransferForcedRouteUnavailable => "При текущей политике маршрутизации нет доступного маршрута передачи",
        TextKey::TransferUnsupportedSelection => {
            "Выбранные данные невозможно передать на это устройство"
        }
        TextKey::TransferDirectoryUnsupported => {
            "Удалённое устройство не поддерживает передачу каталогов"
        }
        TextKey::TransferRelayInactive => "Превышено время передачи из-за неактивности",
        TextKey::TransferConnectionClosed => "Соединение закрыто",
        TextKey::TransferSizeMismatch => "Размер файла не совпадает",
        TextKey::TransferHttpsIncomplete => "HTTPS-передача не завершена",
        TextKey::TransferOfferExpired => "Срок действия предложения передачи истек",
        TextKey::TransferLanFailed => "Ошибка LAN-соединения",
        TextKey::TransferRouteMismatch => "Маршрут плоскости управления не совпадает",
        TextKey::DeviceNotConnected => "Устройство не подключено",
        TextKey::PairingRequestMissing => "Запрос сопряжения не существует или истек",
        TextKey::PairingRequestEnded => "Запрос сопряжения завершен",
        TextKey::LanDeviceNotFound => "LAN-устройство не найдено",
        TextKey::LanDeviceAddressInvalid => "Недопустимый адрес LAN-устройства",
        TextKey::LanPeerNotConnected => "LAN-пир не подключен",
        TextKey::LanPeerUnavailable => "LAN-пир недоступен",
        TextKey::CloudNotConnected => "Облачное подключение не установлено",
        TextKey::CloudUnavailable => "Облачное подключение недоступно",
    }
}
