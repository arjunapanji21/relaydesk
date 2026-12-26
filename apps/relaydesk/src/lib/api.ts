// Typed Tauri IPC for the M1 + M2 + M3 commands (src-tauri/src/lib.rs).
// M1 commands: app_health, list_threads_cmd, list_workers_cmd,
// list_site_drivers_cmd.
// M2 commands: list_messages_cmd, list_queue_cmd, dispatch_cmd,
// create_account_cmd, set_worker_status_cmd, open_account_view_cmd,
// close_account_view_cmd, worker_report_result (called from worker
// webviews, not from this shell).
// M3 commands: tunnel profile CRUD, tunnel start/stop/status,
// kill-switch state, per-worker routing, bypass domains, geo-guard
// status.
import { invoke } from "@tauri-apps/api/core";

export interface Health {
  ok: boolean;
  version: string;
  db_path: string;
  queue_reset: number;
  workers_reset: number;
}

export interface Thread {
  id: string;
  title: string;
  is_pinned: boolean;
  created_at: number;
  updated_at: number;
  preview?: string | null;
  unread_count?: number;
}

export interface Worker {
  id: string;
  alias: string;
  display_name: string;
  display_name_source?: string;
  driver_id: string;
  partition_dir: string;
  network_mode: string;
  status: string;
  is_enabled: boolean;
  last_used_at: number | null;
  health_status?: string;
  health_detail?: string | null;
  health_checked_at?: number | null;
}

export interface SiteDriver {
  id: string;
  name: string;
  default_url: string;
  stability_ms: number;
  is_builtin: boolean;
}

export interface ExtractedUrl {
  url: string;
  domain: string;
}

export interface Message {
  id: string;
  thread_id: string;
  direction: "outbound_user" | "inbound_ai" | "system_notice";
  sender_alias: string;
  target_directive: string | null;
  content_text: string;
  extracted_urls: ExtractedUrl[];
  images?: string[];
  status: "queued" | "dispatched" | "completed" | "failed";
  error_reason: string | null;
  created_at: number;
  completed_at: number | null;
}

export interface QueueItem {
  id: string;
  message_id: string;
  account_id: string;
  prompt_text: string;
  status: "pending" | "running" | "done" | "cancelled";
  created_at: number;
  started_at: number | null;
  finished_at: number | null;
  alias: string | null;
  attempt_count?: number;
}

export interface DispatchTarget {
  account_id: string;
  alias: string;
  queue_id: string;
  execution:
    | "injected"
    | "queued"
    | "awaiting_webview"
    | "blocked_kill_switch"
    | "blocked_tunnel_down"
    | "blocked_no_profile"
    | "blocked_geo_guard";
}

export interface TunnelProfile {
  id: string;
  name: string;
  protocol: string;
  secret_state: "missing" | "stored";
  local_socks_port: number | null;
  expected_country: string;
  last_verified_ip: string | null;
  last_verified_country: string | null;
  status: "disconnected" | "connecting" | "connected" | "error";
  bytes_tx: number;
  bytes_rx: number;
  is_default_us: boolean;
  created_at: number;
  updated_at: number;
}

export interface TunnelSession {
  profile_id: string;
  profile_name: string;
  socks_port: number;
  exit_country: string | null;
  started_at_ms: number;
}

export interface TunnelStatus {
  wireproxy: "bundled" | "installed" | "not_installed";
  keychain_available: boolean;
  secret_store: string;
  kill_switch: "disarmed" | "armed" | "triggered";
  kill_reason: string | null;
  session: TunnelSession | null;
  smart_port: number | null;
  smart_proxy_up: boolean;
  auto_connect: boolean;
  auto_connect_error: string | null;
}

export interface WorkerRouting {
  account_id: string;
  alias: string;
  network_mode: string;
  tunnel_profile_id: string | null;
  require_us_exit: boolean;
  block_heavy_media: boolean;
}

export interface BypassDomain {
  id: string;
  domain: string;
  include_subdomains: boolean;
  tunnel_profile_id: string | null;
  is_enabled: boolean;
  created_at: number;
}

export interface GeoGuardView {
  allowed: boolean;
  reason: string | null;
  message: string | null;
}

export interface DispatchResult {
  message_id: string;
  targets: DispatchTarget[];
}

export function appHealth(): Promise<Health> {
  return invoke<Health>("app_health");
}

export function listThreads(): Promise<Thread[]> {
  return invoke<Thread[]>("list_threads_cmd");
}

export function listWorkers(): Promise<Worker[]> {
  return invoke<Worker[]>("list_workers_cmd");
}

export function listSiteDrivers(): Promise<SiteDriver[]> {
  return invoke<SiteDriver[]>("list_site_drivers_cmd");
}

export function listMessages(threadId: string): Promise<Message[]> {
  return invoke<Message[]>("list_messages_cmd", { threadId });
}

export function listQueue(): Promise<QueueItem[]> {
  return invoke<QueueItem[]>("list_queue_cmd");
}

export interface WorkerDiag {
  queue_id: string;
  input_found: boolean;
  submit_action: string;
  composer_cleared: boolean;
  detail: string;
  at_ms: number;
}

export function getWorkerDiag(accountId: string): Promise<WorkerDiag | null> {
  return invoke<WorkerDiag | null>("get_worker_diag_cmd", { accountId });
}

export function cancelQueueItem(queueId: string): Promise<void> {
  return invoke<void>("cancel_queue_item_cmd", { queueId });
}

export function dispatch(
  threadId: string,
  rawText: string,
): Promise<DispatchResult> {
  return invoke<DispatchResult>("dispatch_cmd", { threadId, rawText });
}

export function createAccount(input: {
  alias: string;
  displayName: string;
  driverId: string;
  networkMode: string;
  tunnelProfileId?: string | null;
}): Promise<Worker> {
  return invoke<Worker>("create_account_cmd", {
    alias: input.alias,
    displayName: input.displayName,
    driverId: input.driverId,
    networkMode: input.networkMode,
    tunnelProfileId: input.tunnelProfileId ?? null,
  });
}

export function listTunnelProfiles(): Promise<TunnelProfile[]> {
  return invoke<TunnelProfile[]>("list_tunnel_profiles_cmd");
}

export function createTunnelProfile(input: {
  name: string;
  protocol: string;
  configText: string;
  localSocksPort: number;
  expectedCountry: string;
  isDefaultUs: boolean;
}): Promise<TunnelProfile> {
  return invoke<TunnelProfile>("create_tunnel_profile_cmd", {
    name: input.name,
    protocol: input.protocol,
    configText: input.configText,
    localSocksPort: input.localSocksPort,
    expectedCountry: input.expectedCountry,
    isDefaultUs: input.isDefaultUs,
  });
}

export function deleteTunnelProfile(profileId: string): Promise<void> {
  return invoke<void>("delete_tunnel_profile_cmd", { profileId });
}

export function setDefaultTunnelProfile(profileId: string): Promise<void> {
  return invoke<void>("set_default_tunnel_profile_cmd", { profileId });
}

export function startTunnel(profileId: string): Promise<TunnelSession> {
  return invoke<TunnelSession>("start_tunnel_cmd", { profileId });
}

export function stopTunnel(): Promise<void> {
  return invoke<void>("stop_tunnel_cmd");
}

export function tunnelStatus(): Promise<TunnelStatus> {
  return invoke<TunnelStatus>("tunnel_status_cmd");
}

export function recheckTunnelEnvironment(): Promise<TunnelStatus> {
  return invoke<TunnelStatus>("recheck_tunnel_environment_cmd");
}

export function resetKillSwitch(): Promise<void> {
  return invoke<void>("reset_kill_switch_cmd");
}

export function tripKillSwitch(reason: string): Promise<void> {
  return invoke<void>("trip_kill_switch_cmd", { reason });
}

export function listWorkerRouting(): Promise<WorkerRouting[]> {
  return invoke<WorkerRouting[]>("list_worker_routing_cmd");
}

export function setWorkerRouting(input: {
  accountId: string;
  networkMode: string;
  tunnelProfileId?: string | null;
  requireUsExit: boolean;
  blockHeavyMedia: boolean;
}): Promise<WorkerRouting> {
  return invoke<WorkerRouting>("set_worker_routing_cmd", {
    accountId: input.accountId,
    networkMode: input.networkMode,
    tunnelProfileId: input.tunnelProfileId ?? null,
    requireUsExit: input.requireUsExit,
    blockHeavyMedia: input.blockHeavyMedia,
  });
}

export function listBypassDomains(): Promise<BypassDomain[]> {
  return invoke<BypassDomain[]>("list_bypass_domains_cmd");
}

export function addBypassDomain(input: {
  domain: string;
  includeSubdomains: boolean;
  tunnelProfileId?: string | null;
}): Promise<BypassDomain> {
  return invoke<BypassDomain>("add_bypass_domain_cmd", {
    domain: input.domain,
    includeSubdomains: input.includeSubdomains,
    tunnelProfileId: input.tunnelProfileId ?? null,
  });
}

export function removeBypassDomain(domainId: string): Promise<void> {
  return invoke<void>("remove_bypass_domain_cmd", { domainId });
}

export function geoGuardStatus(accountId: string): Promise<GeoGuardView> {
  return invoke<GeoGuardView>("geo_guard_status_cmd", { accountId });
}

export function setWorkerStatus(
  accountId: string,
  status: string,
): Promise<Worker> {
  return invoke<Worker>("set_worker_status_cmd", { accountId, status });
}

export function openAccountView(
  accountId: string,
  bounds: Viewport,
): Promise<string> {
  return invoke<string>("open_account_view_cmd", { accountId, bounds });
}

export function closeAccountView(accountId: string): Promise<void> {
  return invoke<void>("close_account_view_cmd", { accountId });
}

export function setAccountViewBounds(
  accountId: string,
  bounds: Viewport,
): Promise<void> {
  return invoke<void>("set_account_view_bounds_cmd", { accountId, bounds });
}

// ---------------------------------------------------------------------------
// M4 — built-in browser + bridge (src-tauri/src/lib.rs).
// ---------------------------------------------------------------------------

export interface BrowserTab {
  id: string;
  title: string;
  url: string;
  network_mode: "direct" | "us" | "smart";
  tunnel_profile_id: string | null;
  tab_order: number;
  is_active: boolean;
  updated_at: number;
}

export interface BridgeStatus {
  enabled: boolean;
  listening: boolean;
  port: number | null;
  bind_addr: string;
  bind_mode: "loopback" | "lan";
  lan_endpoints: string[];
  host_id: string | null;
  paired_devices: number;
  connected_devices: number;
  error: string | null;
}

export interface PairingCode {
  code: string;
  expires_at_ms: number;
  payload: string;
}

export interface PairedDevice {
  id: string;
  device_name: string;
  platform: string;
  last_ip: string | null;
  last_seen_at: number | null;
  revoked_at: number | null;
  created_at: number;
}

export interface Viewport {
  x: number;
  y: number;
  width: number;
  height: number;
}

export function listBrowserTabs(): Promise<BrowserTab[]> {
  return invoke<BrowserTab[]>("list_browser_tabs_cmd");
}

export function createBrowserTab(input: {
  url: string;
  networkMode: string;
  tunnelProfileId?: string | null;
  viewport: Viewport;
}): Promise<BrowserTab> {
  return invoke<BrowserTab>("create_browser_tab_cmd", {
    url: input.url,
    networkMode: input.networkMode,
    tunnelProfileId: input.tunnelProfileId ?? null,
    viewport: input.viewport,
  });
}

export function openBrowserTab(
  tabId: string,
  viewport: Viewport,
): Promise<string> {
  return invoke<string>("open_browser_tab_cmd", { tabId, viewport });
}

export function navigateBrowserTab(
  tabId: string,
  url: string,
  viewport: Viewport,
): Promise<BrowserTab> {
  return invoke<BrowserTab>("navigate_browser_tab_cmd", {
    tabId,
    url,
    viewport,
  });
}

export function setBrowserTabMode(input: {
  tabId: string;
  networkMode: string;
  tunnelProfileId?: string | null;
  viewport: Viewport;
}): Promise<BrowserTab> {
  return invoke<BrowserTab>("set_browser_tab_mode_cmd", {
    tabId: input.tabId,
    networkMode: input.networkMode,
    tunnelProfileId: input.tunnelProfileId ?? null,
    viewport: input.viewport,
  });
}

export function setBrowserTabActive(
  tabId: string,
  viewport: Viewport,
): Promise<void> {
  return invoke<void>("set_browser_tab_active_cmd", { tabId, viewport });
}

export function closeBrowserTab(tabId: string): Promise<void> {
  return invoke<void>("close_browser_tab_cmd", { tabId });
}

export function layoutBrowserViewport(
  tabId: string,
  viewport: Viewport,
): Promise<void> {
  return invoke<void>("layout_browser_viewport_cmd", { tabId, viewport });
}

export function hideBrowserTabs(): Promise<void> {
  return invoke<void>("hide_browser_tabs_cmd");
}

export function browserTabNav(
  tabId: string,
  action: "back" | "forward" | "reload",
): Promise<void> {
  return invoke<void>("browser_tab_nav_cmd", { tabId, action });
}

export function bridgeStatus(): Promise<BridgeStatus> {
  return invoke<BridgeStatus>("bridge_status_cmd");
}

export function generatePairingCode(): Promise<PairingCode> {
  return invoke<PairingCode>("generate_pairing_code_cmd");
}

export function listPairedDevices(): Promise<PairedDevice[]> {
  return invoke<PairedDevice[]>("list_paired_devices_cmd");
}

export function revokeDevice(deviceId: string): Promise<boolean> {
  return invoke<boolean>("revoke_device_cmd", { deviceId });
}

// ---------------------------------------------------------------------------
// M5 — opt-in LAN bridge bind + visual element picker.
// ---------------------------------------------------------------------------

export interface BridgeBindSettings {
  mode: "loopback" | "lan";
  lan_ip: string | null;
  candidates: string[];
  endpoints: string[];
}

export function bridgeBindSettings(): Promise<BridgeBindSettings> {
  return invoke<BridgeBindSettings>("bridge_bind_settings_cmd");
}

export function setBridgeBindMode(input: {
  mode: "loopback" | "lan";
  lanIp?: string | null;
}): Promise<string> {
  return invoke<string>("set_bridge_bind_mode_cmd", {
    mode: input.mode,
    lanIp: input.lanIp ?? null,
  });
}

export interface PickedStep {
  step: string;
  label: string;
  selector: string;
}

export interface CustomSelectors {
  input_selector: string;
  submit_selector: string | null;
  message_selector: string;
  generating_indicator_selector: string | null;
}

export interface PickerStatus {
  account_id: string;
  active: boolean;
  current_step: string | null;
  current_label: string | null;
  current_skippable: boolean;
  picked: PickedStep[];
  is_complete: boolean;
  saved: CustomSelectors | null;
}

export function startPicker(accountId: string): Promise<PickerStatus> {
  return invoke<PickerStatus>("start_picker_cmd", { accountId });
}

export function pickerStatus(accountId: string): Promise<PickerStatus> {
  return invoke<PickerStatus>("picker_status_cmd", { accountId });
}

export function pickerSkip(accountId: string): Promise<PickerStatus> {
  return invoke<PickerStatus>("picker_skip_cmd", { accountId });
}

export function stopPicker(accountId: string): Promise<void> {
  return invoke<void>("stop_picker_cmd", { accountId });
}

export function savePickerSelectors(
  accountId: string,
): Promise<CustomSelectors> {
  return invoke<CustomSelectors>("save_picker_selectors_cmd", { accountId });
}

export function getCustomSelectors(
  accountId: string,
): Promise<CustomSelectors | null> {
  return invoke<CustomSelectors | null>("get_custom_selectors_cmd", {
    accountId,
  });
}

// ---------------------------------------------------------------------------
// 2026-12-17 — prototype UI + reliability commands.
// ---------------------------------------------------------------------------
export interface DispatchDiag {
  id: string; account_id: string; queue_id: string;
  input_found: boolean; submit_action: string; composer_cleared: boolean;
  detail: string; created_at: number;
}
export interface ProfileView {
  has_profile: boolean; name: string; email: string;
  app_lock_enabled: boolean; auto_lock_minutes: number;
  notifications_enabled: boolean; onboarding_done: boolean;
}
export const createThread = (title: string) => invoke<Thread>("create_thread_cmd", { title });
export const renameThread = (threadId: string, title: string) => invoke<void>("rename_thread_cmd", { threadId, title });
export const deleteThread = (threadId: string) => invoke<boolean>("delete_thread_cmd", { threadId });
export const markThreadRead = (threadId: string) => invoke<void>("mark_thread_read_cmd", { threadId });
export const searchMessages = (threadId: string, query: string) => invoke<Message[]>("search_messages_cmd", { threadId, query });
export const updateDriverStability = (driverId: string, stabilityMs: number) => invoke<void>("update_driver_stability_cmd", { driverId, stabilityMs });
export const getWorkerDiags = (accountId: string) => invoke<DispatchDiag[]>("get_worker_diags_cmd", { accountId });
export const checkWorkerHealth = (accountId: string) => invoke<string>("check_worker_health_cmd", { accountId });
export const getProfile = () => invoke<ProfileView>("get_profile_cmd");
export const createProfile = (name: string, email: string, password: string) => invoke<ProfileView>("create_profile_cmd", { name, email, password });
export const updateProfile = (name: string, email: string) => invoke<ProfileView>("update_profile_cmd", { name, email });
export const verifyLocalPassword = (password: string) => invoke<boolean>("verify_local_password_cmd", { password });
export const changeLocalPassword = (current: string, newPassword: string) => invoke<void>("change_local_password_cmd", { current, newPassword });
export const setAppSetting = (key: string, value: string) => invoke<ProfileView>("set_app_setting_cmd", { key, value });
export const exportDatabase = (path: string) => invoke<string>("export_database_cmd", { path });
export const importDatabase = (path: string) => invoke<string>("import_database_cmd", { path });
