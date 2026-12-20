import { invoke } from "@tauri-apps/api/core";
import type {
  AddressBookEntry,
  AddressEntryDraft,
  AppConfig,
  AuthMode,
  ConnectInfo,
  ConnectionIndicatorState,
  ContactInfo,
  DeviceLogin,
  HostStatus,
  LocalFileChunk,
  LocalFileInfo,
  LocalInfo,
  Monitor,
  Peer,
  PresetId,
  RelayCheck,
  RelayDevice,
  RemoteFileEntry,
  SavedDevice,
  SavedLogin,
  SaveConfigResult,
  TrayStatusUpdate,
  UpdateCheck,
} from "./types";

export const api = {
  getConfig: () => invoke<AppConfig>("get_config"),
  saveConfig: (config: AppConfig) => invoke<SaveConfigResult>("save_config", { config }),
  setWindowTitle: (title: string) => invoke<void>("set_window_title", { title }),
  setTrayStatus: (update: TrayStatusUpdate) =>
    invoke<void>("set_tray_status", { update }),
  setConnectionIndicator: (
    visible: boolean,
    peer: string | null,
    allowInput: boolean,
  ) =>
    invoke<void>("set_connection_indicator", { visible, peer, allowInput }),
  getConnectionIndicator: () =>
    invoke<ConnectionIndicatorState>("get_connection_indicator"),
  restartService: () => invoke<void>("restart_service"),
  installUpdateNow: () => invoke<void>("install_update_now"),
  getLocalInfo: () => invoke<LocalInfo>("get_local_info"),
  listMonitors: () => invoke<Monitor[]>("list_monitors"),
  getHostStatus: () => invoke<HostStatus>("get_host_status"),
  testRelay: (url: string, secret: string, register = false) =>
    invoke<RelayCheck>("test_relay", { url, secret, register }),
  listRelayDevices: () => invoke<RelayDevice[]>("list_relay_devices"),
  startHost: (monitorIndex: number) =>
    invoke<HostStatus>("start_host", { monitorIndex }),
  stopHost: () => invoke<void>("stop_host"),
  setPassword: (password: string) =>
    invoke<AppConfig>("set_password", { password }),
  setMasterPassword: (password: string) =>
    invoke<AppConfig>("set_master_password", { password }),
  regeneratePassword: () => invoke<AppConfig>("regenerate_password"),
  regenerateId: () => invoke<AppConfig>("regenerate_id"),
  discoverPeers: (timeoutMs = 2400) =>
    invoke<Peer[]>("discover_peers", { timeoutMs }),
  contactPeer: (target: string) =>
    invoke<ContactInfo>("contact_peer", { target }),
  wakeOnLan: (mac: string) => invoke<void>("wake_on_lan", { mac }),
  lookupMac: (target: string) => invoke<string | null>("lookup_mac", { target }),
  connectPeer: (
    target: string,
    address: string,
    mode: AuthMode,
    password: string,
    preset: PresetId,
    resumeToken?: string,
  ) =>
    invoke<ConnectInfo>("connect_peer", {
      target,
      address,
      mode,
      password,
      preset,
      resumeToken: resumeToken || null,
    }),
  connectToolPeer: (
    target: string,
    address: string,
    mode: AuthMode,
    password: string,
    preset: PresetId,
    tool: "cli" | "files",
    resumeToken?: string,
  ) =>
    invoke<ConnectInfo>("connect_tool_peer", {
      target,
      address,
      mode,
      password,
      preset,
      resumeToken: resumeToken || null,
      tool,
    }),
  requestRemoteUpdate: (target: string, password: string) =>
    invoke<string>("request_remote_update", { target, password }),
  requestRemoteRestart: (target: string, password: string) =>
    invoke<string>("request_remote_restart", { target, password }),
  requestRemoteWindowsUpdate: (target: string, password: string) =>
    invoke<string>("request_remote_windows_update", { target, password }),
  sendPasswordProof: (password: string) =>
    invoke<void>("send_password_proof", { password }),
  disconnectPeer: (viewerId: number) =>
    invoke<void>("disconnect_peer", { viewerId }),
  respondConnectionRequest: (requestId: string, accept: boolean) =>
    invoke<void>("respond_connection_request", { requestId, accept }),
  listSavedDevices: () => invoke<SavedDevice[]>("list_saved_devices"),
  saveDevicePassword: (
    hostId: string,
    label: string,
    target: string,
    password: string,
  ) =>
    invoke<SavedDevice[]>("save_device_password", {
      hostId,
      label,
      target,
      password,
    }),
  getSavedPassword: (hostId: string) =>
    invoke<string | null>("get_saved_password", { hostId }),
  forgetDevicePassword: (hostId: string) =>
    invoke<SavedDevice[]>("forget_device_password", { hostId }),
  listDeviceLogins: () => invoke<SavedLogin[]>("list_device_logins"),
  getDeviceLogin: (hostId: string) =>
    invoke<DeviceLogin | null>("get_device_login", { hostId }),
  saveDeviceLogin: (hostId: string, username: string, password: string) =>
    invoke<void>("save_device_login", { hostId, username, password }),
  forgetDeviceLogin: (hostId: string) =>
    invoke<void>("forget_device_login", { hostId }),
  listAddressBook: () => invoke<AddressBookEntry[]>("list_address_book"),
  saveAddressEntry: (entry: AddressEntryDraft) =>
    invoke<AddressBookEntry[]>("save_address_entry", { entry }),
  deleteAddressEntry: (id: string) =>
    invoke<AddressBookEntry[]>("delete_address_entry", { id }),
  touchAddressEntry: (target: string, label: string, hostId: string) =>
    invoke<AddressBookEntry[]>("touch_address_entry", { target, label, hostId }),
  readClipboard: () => invoke<string | null>("read_clipboard"),
  writeClipboard: (text: string) => invoke<void>("write_clipboard", { text }),
  pickSavePath: (suggested: string) =>
    invoke<string | null>("pick_save_path", { suggested }),
  writeFileChunk: (path: string, data: string, append: boolean) =>
    invoke<void>("write_file_chunk", { path, data, append }),
  localFileInfo: (path: string) =>
    invoke<LocalFileInfo>("local_file_info", { path }),
  listLocalDirectory: (path: string) =>
    invoke<RemoteFileEntry[]>("list_local_directory", { path }),
  readLocalFileChunk: (path: string, offset: number, length: number) =>
    invoke<LocalFileChunk>("read_local_file_chunk", { path, offset, length }),
  beginFileDownload: (transferId: number, path: string) =>
    invoke<void>("begin_file_download", { transferId, path }),
  appendFileDownload: (transferId: number, data: string) =>
    invoke<void>("append_file_download", { transferId, data }),
  appendFileDownloadChunks: (transferId: number, chunks: string[]) =>
    invoke<void>("append_file_download_chunks", { transferId, chunks }),
  finishFileDownload: (transferId: number) =>
    invoke<void>("finish_file_download", { transferId }),
  abortFileDownload: (transferId: number, removeFile: boolean) =>
    invoke<void>("abort_file_download", { transferId, removeFile }),
  checkForUpdate: () => invoke<UpdateCheck>("check_for_update"),
  /**
   * Download the newest installer, verifying the checksum GitHub reports for the
   * asset (or a published `.sha256` sidecar), then start it. The app quits so
   * the installer can replace the running build, which means this call does not
   * resolve on success.
   */
  installUpdate: async (update: UpdateCheck) => {
    if (!update.downloadUrl || !update.fileName) {
      throw new Error("This release has no installer to download.");
    }
    const path = await invoke<string>("download_update", {
      url: update.downloadUrl,
      fileName: update.fileName,
      sha256: update.sha256,
    });
    await invoke("install_update", { path });
  },
};

export function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object" && "message" in error) {
    return String((error as { message: unknown }).message);
  }
  return String(error);
}
