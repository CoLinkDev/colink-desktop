import { invoke } from '@tauri-apps/api/core'

import type {
  AppSettings,
  AppUpdateRelease,
  FileOfferRequest,
  FaultSettings,
  FileTransferRecord,
  BootstrapPayload,
  DeviceInfo,
  LanPairingCandidate,
  LoginPayload,
  MusicProviderConfig,
  MusicProviderMeta,
  CastBoardMonitor,
  CastBoardPlugin,
  CastBoardPluginConfigOverrides,
  CastBoardStatus,
  RegisterPayload,
  RemoteFilesystemDownload,
  RemoteFilesystemListResult,
  RemoteFilesystemRootsResult,
  RemoteFilesystemUpload,
  RemoteTerminalSupport,
  RemoteCameraSupport,
  CameraEntry,
  CameraV2ConfigAck,
  SavedLoginCredentials,
  SendFilePayload,
  SendTextPayload,
  SystemShareFile,
  TextMessageRecord,
  TrafficFilter,
  TrafficList,
  ConflictResolutionPayload,
  NoteAttachmentRecord,
  NoteRecord,
  NoteTagRecord,
  NoteUpsertPayload,
  NotesStorageInfo,
  NotesSyncOutcome,
  AttachmentDeleteOutcome,
  DeviceDeleteOutcome,
  DeveloperSnapshot,
  RouteOverrides,
} from './types'

export function bootstrapApp() {
  return invoke<BootstrapPayload>('bootstrap_app')
}

export function login(payload: LoginPayload) {
  return invoke<BootstrapPayload>('login', { payload })
}

export function registerAccount(payload: RegisterPayload) {
  return invoke<BootstrapPayload>('register_account', { payload })
}

export function logout() {
  return invoke<void>('logout')
}

export function getSavedLogin(serverUrl: string) {
  return invoke<SavedLoginCredentials | null>('get_saved_login', { serverUrl })
}

export function saveSavedLogin(serverUrl: string, payload: SavedLoginCredentials) {
  return invoke<void>('save_saved_login', { serverUrl, payload })
}

export function clearSavedLogin(serverUrl: string) {
  return invoke<void>('clear_saved_login', { serverUrl })
}

export function listDevices() {
  return invoke<DeviceInfo[]>('list_devices')
}

export function refreshDevices() {
  return invoke<DeviceInfo[]>('refresh_devices')
}

export function updateDeviceName(deviceId: string, name: string) {
  return invoke<DeviceInfo[]>('update_device_name', {
    payload: {
      deviceId,
      name,
    },
  })
}

export function deleteDevice(deviceId: string) {
  return invoke<DeviceDeleteOutcome>('delete_device', {
    payload: {
      deviceId,
    },
  })
}

export function rotateDeviceKey(deviceId: string) {
  return invoke<DeviceInfo[]>('rotate_device_key', {
    payload: {
      deviceId,
    },
  })
}

export function listLanPairingCandidates() {
  return invoke<LanPairingCandidate[]>('list_lan_pairing_candidates')
}

export function createPairString(legacy = false) {
  return invoke<string>('create_pair_string', { legacy })
}

export function startLanPairing(deviceId: string) {
  return invoke<void>('start_lan_pairing', {
    payload: { deviceId },
  })
}

export function respondLanPairing(requestId: string, accepted: boolean) {
  return invoke<void>('respond_lan_pairing', {
    payload: { requestId, accepted },
  })
}

export function forgetLanTrust(deviceId: string) {
  return invoke<DeviceInfo[]>('forget_lan_trust', {
    payload: { deviceId },
  })
}

export function getSettings() {
  return invoke<AppSettings>('get_settings')
}

export function updateSettings(settings: AppSettings) {
  return invoke<AppSettings>('update_settings', { settings })
}

export function getDeveloperSnapshot() {
  return invoke<DeveloperSnapshot>('get_developer_snapshot')
}

export function updateDeveloperRoutes(routes: RouteOverrides) {
  return invoke<DeveloperSnapshot>('update_developer_routes', { routes })
}

export function updateDeveloperFaults(faults: FaultSettings) {
  return invoke<DeveloperSnapshot>('update_developer_faults', { faults })
}

export function resetDeveloperOverrides() {
  return invoke<DeveloperSnapshot>('reset_developer_overrides')
}

export function listTrafficEvents(filter: TrafficFilter, limit = 200) {
  return invoke<TrafficList>('list_traffic_events', { filter, limit })
}

export function clearTrafficEvents() {
  return invoke<void>('clear_traffic_events')
}

/** Resolves to the written path, or null when the save dialog was cancelled. */
export function exportTrafficEvents(filter: TrafficFilter) {
  return invoke<string | null>('export_traffic_events', { filter })
}

export function openLogFolder() {
  return invoke<void>('open_log_folder')
}

export function getPendingShareFiles() {
  return invoke<SystemShareFile[]>('get_pending_share_files')
}

export function getMusicProviders() {
  return invoke<MusicProviderConfig[]>('get_music_providers')
}

export function updateMusicProviders(providers: MusicProviderConfig[]) {
  return invoke<void>('update_music_providers', { providers })
}

export function listAvailableMusicProviders() {
  return invoke<MusicProviderMeta[]>('list_available_music_providers')
}

export function listCastBoardMonitors() {
  return invoke<CastBoardMonitor[]>('list_castboard_monitors')
}

export function getCastBoardStatus() {
  return invoke<CastBoardStatus>('get_castboard_status')
}

export function openCastBoardOnMonitor(monitorId: string, language: string) {
  return invoke<void>('open_castboard_on_monitor', { monitorId, language })
}

export function stopCastBoard() {
  return invoke<void>('stop_castboard')
}

export function listCastBoardPlugins() {
  return invoke<CastBoardPlugin[]>('list_castboard_plugins')
}

export function getCastBoardPluginConfig(id: string) {
  return invoke<CastBoardPluginConfigOverrides>('get_castboard_plugin_config', { id })
}

export function updateCastBoardPluginConfig(id: string, overrides: CastBoardPluginConfigOverrides) {
  return invoke<void>('update_castboard_plugin_config', { id, overrides })
}

export function pickCastBoardPlugin() {
  return invoke<CastBoardPlugin | null>('pick_castboard_plugin')
}

export function importCastBoardPlugin(filePath: string) {
  return invoke<CastBoardPlugin>('import_castboard_plugin', { filePath })
}

export function toggleCastBoardPlugin(id: string, enabled: boolean) {
  return invoke<void>('toggle_castboard_plugin', { id, enabled })
}

export function deleteCastBoardPlugin(id: string) {
  return invoke<void>('delete_castboard_plugin', { id })
}

export function checkUpdate() {
  return invoke<AppUpdateRelease | null>('check_update')
}

export function openUpdateDownload(url: string) {
  return invoke<void>('open_update_download', { url })
}

export function installTauriUpdate() {
  return invoke<void>('install_tauri_update')
}

export function pickDownloadDirectory() {
  return invoke<string | null>('pick_download_directory')
}

export function sendText(payload: SendTextPayload) {
  return invoke<TextMessageRecord>('send_text', { payload })
}

export function pickFiles(multiple = true) {
  return invoke<string[]>('pick_files', { multiple })
}

export function pickFolders(multiple = true) {
  return invoke<string[]>('pick_folders', { multiple })
}

export function sendFiles(payload: SendFilePayload) {
  return invoke<FileTransferRecord[]>('send_files', { payload })
}

export function listRemoteFilesystemRoots(deviceId: string) {
  return invoke<RemoteFilesystemRootsResult>('list_remote_filesystem_roots', { deviceId })
}

export function listRemoteFilesystem(deviceId: string, path: string, offset?: number) {
  return invoke<RemoteFilesystemListResult>('list_remote_filesystem', {
    payload: { deviceId, path, offset },
  })
}

export function downloadRemoteFilesystemFile(deviceId: string, path: string) {
  return invoke<RemoteFilesystemDownload>('download_remote_filesystem_file', {
    payload: { deviceId, path },
  })
}

export function uploadRemoteFilesystemFile(deviceId: string, path: string, sourcePath: string) {
  return invoke<RemoteFilesystemUpload>('upload_remote_filesystem_file', {
    payload: { deviceId, path, sourcePath },
  })
}

export function listRemoteFilesystemDownloads() {
  return invoke<RemoteFilesystemDownload[]>('list_remote_filesystem_downloads')
}

export function listRemoteFilesystemUploads() {
  return invoke<RemoteFilesystemUpload[]>('list_remote_filesystem_uploads')
}

export function cancelTransfer(fileId: string) {
  return invoke<void>('cancel_transfer', { fileId })
}

export function openReceivedFile(fileId: string) {
  return invoke<void>('open_received_file', { fileId })
}

export function revealReceivedFile(fileId: string) {
  return invoke<void>('reveal_received_file', { fileId })
}

export function clearTransfers() {
  return invoke<void>('clear_transfers')
}

export function pendingFileOffers() {
  return invoke<FileOfferRequest[]>('pending_file_offers')
}

export function respondFileOffer(sessionId: string, accepted: boolean, destinationPath?: string) {
  return invoke<void>('respond_file_offer', {
    payload: { sessionId, accepted, destinationPath },
  })
}

export function openTerminal(deviceId: string, cols: number, rows: number) {
  return invoke<string>('open_terminal', { deviceId, cols, rows })
}

export function getRemoteTerminalSupport(deviceId: string) {
  return invoke<RemoteTerminalSupport>('get_remote_terminal_support', { deviceId })
}

export function writeTerminal(deviceId: string, sessionId: string, data: string) {
  return invoke<void>('write_terminal', { deviceId, sessionId, data })
}

export function resizeTerminal(deviceId: string, sessionId: string, cols: number, rows: number) {
  return invoke<void>('resize_terminal', { deviceId, sessionId, cols, rows })
}

export function closeTerminal(deviceId: string, sessionId: string) {
  return invoke<void>('close_terminal', { deviceId, sessionId })
}

export function getRemoteCameraSupport(deviceId: string) { return invoke<RemoteCameraSupport>('get_remote_camera_support', { deviceId }) }
export function getRemoteCameraTransportHint(deviceId: string) { return invoke<'lan' | 'relay'>('get_remote_camera_transport_hint', { deviceId }) }
export function listRemoteCameras(deviceId: string) { return invoke<CameraEntry[]>('list_remote_cameras', { deviceId }) }
export function openRemoteCamera(deviceId: string, cameraId: string, preferredCodecs: string[], width = 0, height = 0, fps = 0) { return invoke<string>('open_remote_camera', { deviceId, cameraId, preferredCodecs, width, height, fps }) }
export function configureRemoteCamera(deviceId: string, sessionId: string, width: number, height: number, fps: number) { return invoke<CameraV2ConfigAck>('configure_remote_camera', { deviceId, sessionId, width, height, fps }) }

export function sendCameraAlive(deviceId: string, sessionId: string) { return invoke<void>('send_camera_alive', { deviceId, sessionId }) }
export function closeRemoteCamera(deviceId: string, sessionId: string) { return invoke<void>('close_remote_camera', { deviceId, sessionId }) }

// ---------- Cloud Notes ----------

export function notesList() {
  return invoke<NoteRecord[]>('notes_list')
}

export function notesGet(id: string) {
  return invoke<NoteRecord | null>('notes_get', { payload: { id } })
}

export function notesNewId() {
  return invoke<string>('notes_new_id')
}

export function notesUpsert(payload: NoteUpsertPayload) {
  return invoke<NoteRecord>('notes_upsert', { payload })
}

export function notesDelete(id: string) {
  return invoke<NoteRecord>('notes_delete', { payload: { id } })
}

export function notesTagsList() {
  return invoke<NoteTagRecord[]>('notes_tags_list')
}

export function notesTagsCreate(name: string) {
  return invoke<NoteTagRecord>('notes_tags_create', { payload: { name } })
}

export function notesTagsRename(id: string, name: string) {
  return invoke<NoteTagRecord>('notes_tags_rename', { payload: { id, name } })
}

export function notesTagsDelete(id: string) {
  return invoke<void>('notes_tags_delete', { payload: { id } })
}

export function notesAttachmentsStage(path: string, kind: 'image' | 'file') {
  return invoke<NoteAttachmentRecord>('notes_attachments_stage', { payload: { path, kind } })
}

export function notesAttachmentsList() {
  return invoke<NoteAttachmentRecord[]>('notes_attachments_list')
}

export function notesAttachmentsDelete(id: string) {
  return invoke<AttachmentDeleteOutcome>('notes_attachments_delete', { payload: { id } })
}

export function notesAttachmentsResolvePath(id: string) {
  return invoke<string>('notes_attachments_resolve_path', { payload: { id } })
}

export function notesAttachmentsOpen(id: string) {
  return invoke<void>('notes_attachments_open', { payload: { id } })
}

export function notesSync() {
  return invoke<NotesSyncOutcome>('notes_sync')
}

export function notesResolveConflict(payload: ConflictResolutionPayload) {
  return invoke<NoteRecord>('notes_resolve_conflict', { payload })
}

export function notesStorage() {
  return invoke<NotesStorageInfo>('notes_storage')
}

export function controlConfirmRespond(id: string, accept: boolean) {
  return invoke<void>('control_confirm_respond', { id, accept })
}
