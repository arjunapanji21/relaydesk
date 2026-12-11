// Typed Tauri IPC for the M1 + M2 commands (src-tauri/src/lib.rs).
// M1 commands: app_health, list_threads_cmd, list_workers_cmd,
// list_site_drivers_cmd.
// M2 commands: list_messages_cmd, list_queue_cmd, dispatch_cmd,
// create_account_cmd, set_worker_status_cmd, open_account_view_cmd,
// close_account_view_cmd, worker_report_result (called from worker
// webviews, not from this shell).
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
}

export interface Worker {
  id: string;
  alias: string;
  display_name: string;
  driver_id: string;
  partition_dir: string;
  network_mode: string;
  status: string;
  is_enabled: boolean;
  last_used_at: number | null;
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
}

export interface DispatchTarget {
  account_id: string;
  alias: string;
  queue_id: string;
  execution: "injected" | "queued" | "awaiting_webview";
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
}): Promise<Worker> {
  return invoke<Worker>("create_account_cmd", {
    alias: input.alias,
    displayName: input.displayName,
    driverId: input.driverId,
    networkMode: input.networkMode,
  });
}

export function setWorkerStatus(
  accountId: string,
  status: string,
): Promise<Worker> {
  return invoke<Worker>("set_worker_status_cmd", { accountId, status });
}

export function openAccountView(accountId: string): Promise<string> {
  return invoke<string>("open_account_view_cmd", { accountId });
}

export function closeAccountView(accountId: string): Promise<void> {
  return invoke<void>("close_account_view_cmd", { accountId });
}
