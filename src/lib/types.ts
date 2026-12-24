import { resolveLanguage } from '../i18n'
import { isReleaseBuild } from './app-meta'

export type DevicePlatform = 'windows' | 'macos' | 'linux' | 'android' | 'ios' | 'unknown'

export interface AppSettings {
  serverUrl: string
  autoStart: boolean
  startMinimized: boolean
  downloadPath: string
  autoAcceptFileOffers: boolean
  developerEnabled: boolean
  recordTraffic: boolean
  cliControlEnabled: boolean
  cliControlAllowBrowser: boolean
  cliControlAllowRemote: boolean
  language: string
}

export type MessageRouteOverride = 'auto' | 'lanOnly' | 'relayOnly'
export type FileRouteOverride = 'auto' | 'lanOnly' | 'tunnelOnly'

export interface RouteOverrides {
  messageGlobal: MessageRouteOverride
  messageDevices: Record<string, MessageRouteOverride>
  fileGlobal: FileRouteOverride
  fileDevices: Record<string, FileRouteOverride>
}

export interface SendFault { prefix: string; remaining: number; fired: number }
export interface StreamFault { afterBytes: number | null; afterSeconds: number | null; repeat: 'once' | 'everyAttempt'; fired: number }
export interface TunnelRestFault {
  operation: 'availability' | 'allocate' | 'ticket' | 'cancel' | 'any'
  error: 'code7001' | 'code7003' | 'code7005' | 'code7006' | 'code7007' | 'code7008' | 'code2020' | 'code2021' | 'code2022' | 'http503' | 'bare404' | 'invalidResponse'
  remaining: number
  fired: number
}
export interface NodeFault { closeCode: number | null; remaining: number; fired: number }
export type ServerFaultError = 'http401' | 'http503' | 'timeout' | 'invalidResponse' | { code: number }
export interface ServerFault { pathPrefix: string; error: ServerFaultError; remaining: number; fired: number }
export interface FaultSettings {
  lan: { send: SendFault | null; stream: StreamFault | null; bandwidthKbps: number }
  cloud: { send: SendFault | null }
  tunnel: { rest: TunnelRestFault | null; node: NodeFault | null; stream: StreamFault | null; bandwidthKbps: number }
  server: ServerFault | null
}

export interface DeveloperSnapshot {
  routes: RouteOverrides
  faults: FaultSettings
  activeItems: string[]
}

export type TrafficCategory = 'lan' | 'cloud' | 'tunnel' | 'server' | 'data' | 'other'

export interface TrafficEvent {
  id: number | null
  createdAt: number
  direction: 'out' | 'in'
  category: TrafficCategory
  peerDeviceId: string | null
  peerName: string | null
  route: string | null
  kind: string
  sizeBytes: number
  status: string
  durationMs: number
  attempt: number | null
  correlationId: string | null
  sessionId: string | null
  detail: string
  body: string | null
  isError: boolean
  feature: string
}

export interface TrafficFilter {
  category?: TrafficCategory
  feature?: string
  direction?: 'out' | 'in'
  peerDeviceId?: string
  errorsOnly: boolean
  search: string
  afterId?: number
  beforeId?: number
}

export interface TrafficList {
  events: TrafficEvent[]
  matching: number
  total: number
  dropped: number
}

export interface SessionSummary {
  userId: string
  username: string
}

export interface LocalDeviceSummary {
  deviceId: string
  name: string
  deviceType: DevicePlatform
}

export interface DeviceInfo {
  deviceId: string
  name: string
  type: DevicePlatform
  online: boolean
  cloudAvailable: boolean
  lastSeen: string | null
  publicKey: string
  publicKeyUpdatedAt: number | null
  localIp: string | null
  localPort: number | null
  lanAvailable: boolean
  lanState: 'alive' | 'suspect' | 'unavailable'
  activeRoute: string | null
  deviceSources: string[]
  trustedByLan: boolean
  trustedByCloud: boolean
  securityState: string
}

export interface LanPairingCandidate {
  deviceId: string
  name: string
  type: DevicePlatform
  ip: string
  port: number
  state: string
}

export interface LanPairingRequest {
  requestId: string
  deviceId: string
  name: string
  code: string
  reason: 'unknown_device' | string
  publicKey: string
  initiatedLocally: boolean
  error?: string
}

export interface LanPairingCompleted {
  requestId: string
  deviceId: string
}

export interface LanPairingFailed {
  requestId: string
  deviceId: string
  reason: string
  message: string
}

export interface CloudStatus {
  state: 'disconnected' | 'connecting' | 'connected' | 'reconnecting'
  connected: boolean
  attempt: number
  lastError: string | null
}

export interface BootstrapPayload {
  settings: AppSettings
  session: SessionSummary | null
  devices: DeviceInfo[]
  device: LocalDeviceSummary | null
  cloud: CloudStatus
  messages: TextMessageRecord[]
  transfers: FileTransferRecord[]
}

export interface AppUpdateRelease {
  version: string
  releaseNotes: string
  publishedAt: string
  assets: AppUpdateAsset[]
  automaticInstallAvailable: boolean
  /** Versions from the latest release down to the one after the installed version, newest first. */
  releases: AppReleaseNotes[]
}

export interface AppReleaseNotes {
  version: string
  releaseNotes: string
  publishedAt: string
}

export interface AppUpdateAsset {
  name: string
  size: number
  downloadUrl: string
  sha256?: string
}

export interface LoginPayload {
  serverUrl: string
  identifier: string
  password: string
}

export interface SavedLoginCredentials {
  identifier: string
  password: string | null
  rememberPassword: boolean
}

export interface RegisterPayload {
  serverUrl: string
  email: string
  username: string
  password: string
}

export interface TextMessageRecord {
  messageId: string
  deviceId: string
  direction: 'inbound' | 'outbound'
  text: string
  route: string
  createdAt: number
  deliveredAt: number | null
}

export interface FileTransferRecord {
  fileId: string
  deviceId: string
  direction: 'inbound' | 'outbound'
  fileName: string
  fileSize: number
  transferredBytes: number
  totalChunks: number
  status: string
  checksum: string
  route: string
  tempPath: string | null
  finalPath: string | null
  error: string | null
  protocol: string
  itemCount: number
  fileCount: number
  dirCount: number
  topLevelNames: string[]
  retryCount: number
  resultJson: string | null
  createdAt: number
  updatedAt: number
}

export interface FileOfferRequest {
  sessionId: string
  deviceId: string
  deviceName: string
  fileName: string
  fileSize: number
  purpose: 'transfer' | 'filesystemDownload'
  protocol: string
  itemCount: number
  fileCount: number
  dirCount: number
  topLevelNames: string[]
  skippedCount: number
}

export interface SystemShareFile {
  path: string
  name: string
  size: number
}

export interface TransferProgressPayload {
  record: FileTransferRecord
  bytesPerSecond: number
}

export interface TransferPreparingPayload {
  current: number
  total: number
}

export interface MusicProviderConfig {
  id: string
  enabled: boolean
  priority: number
}

export interface MusicProviderMeta {
  id: string
  name: string
  implemented: boolean
}

export interface CastBoardMonitor {
  id: string
  name: string
  x: number
  y: number
  width: number
  height: number
  scaleFactor: number
}

export type CastBoardState = 'closed' | 'opening' | 'open' | 'closing' | 'failed'

export interface CastBoardStatus {
  state: CastBoardState
  monitor: CastBoardMonitor | null
  message: string | null
}

export type CastBoardPluginConfigValue = boolean | number | string

interface CastBoardPluginConfigFieldBase {
  default: CastBoardPluginConfigValue
  title?: Record<string, string>
  description?: Record<string, string>
}

export interface CastBoardPluginBooleanConfigField extends CastBoardPluginConfigFieldBase {
  type: 'boolean'
  default: boolean
}

export interface CastBoardPluginNumberConfigField extends CastBoardPluginConfigFieldBase {
  type: 'number' | 'integer'
  default: number
  minimum?: number
  maximum?: number
}

export interface CastBoardPluginStringConfigField extends CastBoardPluginConfigFieldBase {
  type: 'string'
  default: string
  format?: 'password'
  enum?: string[]
  enumTitles?: Record<string, Record<string, string>>
}

export type CastBoardPluginConfigField =
  | CastBoardPluginBooleanConfigField
  | CastBoardPluginNumberConfigField
  | CastBoardPluginStringConfigField

export interface CastBoardPluginConfigSchema {
  type: 'object'
  additionalProperties: false
  properties: Record<string, CastBoardPluginConfigField>
}

export type CastBoardPluginConfigOverrides = Record<string, CastBoardPluginConfigValue>

export interface CastBoardPlugin {
  id: string
  name: Record<string, string>
  description: Record<string, string> | null
  version: string
  minCastBoardVersion: string
  type: 'navigable' | 'transient'
  entry: string
  configSchema: CastBoardPluginConfigSchema | null
  enabled: boolean
  installedAt: number
}

export interface SendTextPayload {
  deviceId: string
  text: string
}

export interface SendFilePayload {
  deviceId: string
  paths: string[]
}

export interface RemoteFilesystemRoot {
  path: string
  label?: string | null
  totalBytes?: number | null
  freeBytes?: number | null
}

export interface RemoteFilesystemEntry {
  name: string
  kind: 'directory' | 'file' | 'symlink' | 'other'
  size?: number | null
  modified?: number | null
  created?: number | null
  readonly: boolean
  hidden: boolean
}

export interface RemoteFilesystemRootsResult {
  roots: RemoteFilesystemRoot[]
}

export interface RemoteFilesystemListResult {
  path: string
  entries: RemoteFilesystemEntry[]
  total: number
  offset: number
  hasMore: boolean
}

export interface RemoteFilesystemDownload {
  requestId: string
  deviceId: string
  remotePath: string
  requestedAt: number
  sessionId: string | null
  error: string | null
}

export interface RemoteFilesystemUpload {
  requestId: string
  deviceId: string
  remotePath: string
  requestedAt: number
  sessionId: string | null
  error: string | null
}

export type RemoteTerminalSupport = 'unknown' | 'supported' | 'unsupported'
export type RemoteCameraSupport = RemoteTerminalSupport

export interface CameraFpsRange {
  min: number
  max: number
}

export interface CameraResolution {
  width: number
  height: number
  fps?: CameraFpsRange[]
}

export interface CameraCapabilities {
  resolutions: CameraResolution[]
  fpsRange?: CameraFpsRange | null
}

export interface CameraEntry {
  cameraId: string
  label: string
  position?: string | null
  capabilities?: CameraCapabilities | null
}

export interface CameraMode {
  width: number
  height: number
  fps: number
}

export interface CameraV2ConfigAck {
  sessionId: string
  applied: boolean
  width?: number
  height?: number
  fps?: number
  effectiveFromSequence?: number
  reason?: string
  message?: string
}

export type NoteSyncState = 'synced' | 'pending' | 'pendingDelete' | 'conflict' | 'conflictDelete'

export type NoteConflictKind = 'edit' | 'cloudDeleted' | 'delete'

export interface NoteRecord {
  id: string
  title: string
  markdown: string
  tagIds: string[]
  attachmentIds: string[]
  revision: number
  baseRevision: number
  syncState: NoteSyncState
  conflictKind: NoteConflictKind | null
  conflictTitle: string | null
  conflictMarkdown: string | null
  conflictTagIds: string[] | null
  conflictAttachmentIds: string[] | null
  conflictRevision: number | null
  ancestorTitle: string
  ancestorMarkdown: string
  ancestorTagIds: string[]
  ancestorAttachmentIds: string[]
  ancestorRevision: number
  deleted: boolean
  createdAt: number
  updatedAt: number
}

export interface NoteTagRecord {
  id: string
  name: string
  revision: number
  baseRevision: number
  syncState: NoteSyncState
  deleted: boolean
  createdAt: number
  updatedAt: number
}

export interface NoteAttachmentRecord {
  id: string
  kind: 'image' | 'file' | string
  fileName: string
  mediaType: string
  size: number
  sha256: string
  syncState: NoteSyncState
  deleted: boolean
  createdAt: number
}

export interface NoteUpsertPayload {
  id?: string
  title: string
  markdown: string
  tagIds: string[]
  attachmentIds: string[]
}

export interface ConflictResolutionPayload {
  noteId: string
  resolution: 'local' | 'cloud' | 'merged' | 'confirm_delete' | 'cancel_delete'
  title?: string
  markdown?: string
  tagIds?: string[]
  attachmentIds?: string[]
}

export interface NotesSyncOutcome {
  status: 'ok' | 'offline' | 'unsupported' | 'storage_full' | 'error'
  pushedNotes: number
  pushedTags: number
  pushedAttachments: number
  pulledNotes: number
  pulledTags: number
  conflicts: number
  repairedReferences: number
}

export interface AttachmentDeleteOutcome {
  unsupported: boolean
}

export interface DeviceDeleteOutcome {
  devices: DeviceInfo[]
  notFound: boolean
}

export interface NotesStorageInfo {
  usedBytes: number
  limitBytes: number
  remainingBytes: number
  attachmentBytes: number
  markdownBytes: number
  maxAttachmentBytes: number
  maxMarkdownBytes: number
}

export const defaultSettings: AppSettings = {
  serverUrl: 'https://sync.colink.evative7.host',
  autoStart: isReleaseBuild,
  startMinimized: false,
  downloadPath: '',
  autoAcceptFileOffers: true,
  developerEnabled: !isReleaseBuild,
  recordTraffic: true,
  cliControlEnabled: true,
  cliControlAllowBrowser: false,
  cliControlAllowRemote: false,
  language: resolveLanguage(),
}

export const defaultDeveloperSnapshot: DeveloperSnapshot = {
  routes: {
    messageGlobal: 'auto',
    messageDevices: {},
    fileGlobal: 'auto',
    fileDevices: {},
  },
  faults: {
    lan: { send: null, stream: null, bandwidthKbps: 0 },
    cloud: { send: null },
    tunnel: { rest: null, node: null, stream: null, bandwidthKbps: 0 },
    server: null,
  },
  activeItems: [],
}

export const defaultCloudStatus: CloudStatus = {
  state: 'disconnected',
  connected: false,
  attempt: 0,
  lastError: null,
}
