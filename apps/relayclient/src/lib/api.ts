// Typed Tauri IPC for RelayClient (M5, src-tauri/src/lib.rs).
// The Rust side owns the offline SQLite cache (relay-core
// `client_cache`, DATABASE.md §6) and the device-token file store.
// The WebSocket bridge itself lives in TypeScript
// (packages/shared/src/bridgeClient.ts) — this file only moves cached
// rows and tokens between the webview and Rust.
import { invoke } from "@tauri-apps/api/core";

export interface PairedHost {
  host_id: string;
  host_name: string;
  lan_endpoint: string | null;
  tailscale_endpoint: string | null;
  is_active: boolean;
  last_connected_at: number | null;
}

export interface CachedThread {
  id: string;
  title: string;
  is_pinned: boolean;
  created_at: number;
  updated_at: number;
}

export interface CachedMessage {
  id: string;
  thread_id: string;
  client_msg_id: string | null;
  direction: string;
  sender_alias: string;
  content_text: string;
  extracted_urls: { url: string; domain: string }[];
  images?: string[];
  sync_status: "pending_upload" | "synced" | "failed";
  created_at: number;
}

export interface CacheStats {
  threads: number;
  messages: number;
  pending_uploads: number;
  last_sync_at_ms: number | null;
}

export function listHosts(): Promise<PairedHost[]> {
  return invoke<PairedHost[]>("list_hosts_cmd");
}

export function upsertHost(input: {
  hostId: string;
  hostName: string;
  lanEndpoint?: string | null;
  tailscaleEndpoint?: string | null;
}): Promise<void> {
  return invoke<void>("upsert_host_cmd", {
    hostId: input.hostId,
    hostName: input.hostName,
    lanEndpoint: input.lanEndpoint ?? null,
    tailscaleEndpoint: input.tailscaleEndpoint ?? null,
  });
}

export function listCachedThreads(hostId: string): Promise<CachedThread[]> {
  return invoke<CachedThread[]>("list_cached_threads_cmd", { hostId });
}

export function listCachedMessages(threadId: string): Promise<CachedMessage[]> {
  return invoke<CachedMessage[]>("list_cached_messages_cmd", { threadId });
}

export function cacheStats(hostId: string): Promise<CacheStats> {
  return invoke<CacheStats>("cache_stats_cmd", { hostId });
}

export function queuePendingMessage(input: {
  threadId: string;
  clientMsgId: string;
  rawText: string;
}): Promise<string> {
  return invoke<string>("queue_pending_message_cmd", {
    threadId: input.threadId,
    clientMsgId: input.clientMsgId,
    rawText: input.rawText,
  });
}

export function markMessageSynced(input: {
  clientMsgId: string;
  serverMsgId: string;
}): Promise<boolean> {
  return invoke<boolean>("mark_message_synced_cmd", {
    clientMsgId: input.clientMsgId,
    serverMsgId: input.serverMsgId,
  });
}

export function markMessageFailed(clientMsgId: string): Promise<boolean> {
  return invoke<boolean>("mark_message_failed_cmd", { clientMsgId });
}

export function applySnapshot(hostId: string, snapshotJson: string): Promise<void> {
  return invoke<void>("apply_snapshot_cmd", { hostId, snapshotJson });
}

export function storeDeviceToken(hostId: string, token: string): Promise<void> {
  return invoke<void>("store_device_token_cmd", { hostId, token });
}

export function loadDeviceToken(hostId: string): Promise<string | null> {
  return invoke<string | null>("load_device_token_cmd", { hostId });
}

export function clearDeviceToken(hostId: string): Promise<void> {
  return invoke<void>("clear_device_token_cmd", { hostId });
}

export function clientCachePath(): Promise<string> {
  return invoke<string>("client_cache_path_cmd");
}
