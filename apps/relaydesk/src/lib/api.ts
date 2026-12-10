// Typed Tauri IPC for the M1 commands (src-tauri/src/lib.rs).
// M1 commands only: app_health, list_threads_cmd, list_workers_cmd,
// list_site_drivers_cmd. Nothing else is invoked from the shell.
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
