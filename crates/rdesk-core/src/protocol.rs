use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Mods {
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub meta: bool,
}

/// One display the host offers to viewers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInfo {
    pub index: usize,
    #[serde(default)]
    pub name: String,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub primary: bool,
}

fn default_file_ack_count() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ClientMsg {
    /// Opens an authenticated tool-only connection for files and CLI without
    /// starting screen capture. The host keeps it separate from desktop
    /// viewers and does not report it as an active desktop session.
    OpenTools,
    Start {
        fps: u8,
        quality: u8,
        max_width: u16,
        #[serde(default)]
        name: String,
        /// Newer viewers draw the pointer locally from `cursor` messages. The
        /// host then leaves it out of the captured frames.
        #[serde(default)]
        cursor: bool,
        /// Newer viewers understand dirty-region frames: a small header with
        /// the crop position followed by the JPEG.
        #[serde(default)]
        partial: bool,
        /// The viewer can decode hardware H.264 video frames.
        #[serde(default)]
        video: bool,
        /// The viewer supports flow-controlled file transfers, transfer pause,
        /// and chunk acknowledgements. Older viewers leave this false and the
        /// host keeps streaming downloads without waiting for acks.
        #[serde(default)]
        file_v2: bool,
        /// The viewer supports larger transfer chunks and batched chunk
        /// messages. Negotiated separately so older v2 peers keep working.
        #[serde(default)]
        file_v3: bool,
        /// The viewer is connected in view-only mode. The host hides its
        /// local "Remote control active" banner while this is set.
        #[serde(default)]
        view_only: bool,
    },
    Pointer {
        x: f32,
        y: f32,
    },
    Button {
        button: MouseButton,
        down: bool,
        x: f32,
        y: f32,
    },
    Wheel {
        dx: f32,
        dy: f32,
    },
    Key {
        code: String,
        key: String,
        down: bool,
        #[serde(default)]
        mods: Mods,
        #[serde(default)]
        repeat: bool,
    },
    RequestAccess {
        #[serde(default)]
        name: String,
        /// Base64 HMAC of the host password. Sent inside the approval channel so
        /// a correct password can authorize the session.
        #[serde(default)]
        password_proof: Option<String>,
    },
    /// Sent while the host prompt is open when the viewer types the password.
    PasswordProof {
        proof: String,
    },
    Ping {
        stamp: u64,
    },
    /// Asks the host to switch the shared display to a mode that fits the
    /// viewer's available area. Older viewers send physical pixels. Newer
    /// viewers set `logical` and send CSS pixels, letting the host scale by its
    /// own display scaling so mixed-DPI sessions keep the remote UI readable.
    /// Older hosts ignore `logical` and treat the smaller logical area as the
    /// requested physical size, which is the preferred fallback.
    FitDisplay {
        width: u32,
        height: u32,
        #[serde(default)]
        logical: bool,
    },
    /// Types into the remote desktop, for example to fill a sign-in form. The
    /// text is only sent after an explicit viewer action and is never logged.
    TypeText {
        text: String,
    },
    /// Signs in at the remote Windows sign-in or lock screen: type the account,
    /// Tab, type the password, and optionally press Enter.
    Login {
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: String,
        #[serde(default)]
        submit: bool,
        /// Run the secure attention sequence before typing.
        #[serde(default)]
        sas: bool,
        /// Swipe the lock-screen curtain up before typing. The host only uses
        /// this on the Winlogon/secure desktop during an explicit sign-in.
        #[serde(default)]
        dismiss_lock: bool,
    },
    /// Brings up the Windows secure attention sequence (Ctrl+Alt+Del).
    SendSas,
    /// Starts an interactive remote CLI: PowerShell on Windows, bash on Linux.
    ShellStart,
    /// Sends one line of input to the active remote CLI.
    ShellInput {
        data: String,
    },
    /// Stops the active remote CLI.
    ShellStop,
    /// Closes the remote CLI's stdin after queued input so the shell can exit
    /// naturally (for example at the end of piped input).
    ShellEof,
    /// The viewer dropped a video frame; ask the host for a fresh keyframe.
    RequestKeyframe,
    /// Viewer-side diagnostics surfaced in the host log.
    ViewerLog {
        #[serde(default)]
        message: String,
    },
    /// Replaces the remote clipboard with local text.
    Clipboard {
        #[serde(default)]
        text: String,
    },
    /// Lists a remote directory.
    FileList {
        #[serde(default)]
        path: String,
    },
    /// Streams a remote file to the viewer.
    FileDownload {
        transfer_id: u64,
        path: String,
    },
    /// Starts receiving an uploaded file.
    FileUploadStart {
        transfer_id: u64,
        path: String,
        #[serde(default)]
        size: u64,
        #[serde(default)]
        overwrite: bool,
    },
    /// One base64-encoded upload chunk.
    FileChunk {
        transfer_id: u64,
        data: String,
    },
    /// A batch of base64-encoded upload chunks for a v3 host.
    FileChunks {
        transfer_id: u64,
        chunks: Vec<String>,
    },
    FileUploadDone {
        transfer_id: u64,
    },
    /// Pauses or resumes an active download. Newer hosts stop reading and
    /// sending chunks while paused; older hosts ignore this command.
    FileTransferPause {
        transfer_id: u64,
        paused: bool,
    },
    /// Cancels an in-progress upload or download and removes partial uploads.
    FileTransferCancel {
        transfer_id: u64,
    },
    /// Acknowledges received download chunks so the host can keep a bounded
    /// window of chunks in flight instead of buffering a whole large file.
    FileAck {
        transfer_id: u64,
        /// Number of chunks acknowledged; defaults to 1 for older viewers.
        #[serde(default = "default_file_ack_count")]
        count: u32,
    },
    FileMkdir {
        path: String,
    },
    FileDelete {
        path: String,
    },
    FileRename {
        from: String,
        to: String,
    },
    /// Switches the shared display to one advertised by [`ServerMsg::Displays`].
    /// The all-displays sentinel selects the composite virtual desktop.
    SelectDisplay {
        index: usize,
    },
    /// The viewer switched between normal and view-only mode mid-session.
    /// Older hosts ignore this unknown command.
    SetViewOnly {
        enabled: bool,
    },
    /// The authenticated viewer asks this host to install the newest rDesk
    /// release immediately. Hosts without a self-update path ignore it or
    /// answer with an error.
    RemoteUpdate,
    /// The authenticated viewer asks this host to restart the machine now.
    /// Hosts without a restart path answer with an error.
    RemoteRestart,
    /// The authenticated viewer asks a Windows host service to install Windows
    /// updates. Unsupported hosts answer with an error.
    RemoteWindowsUpdate,
    Bye,
    /// Commands added by newer viewers are ignored by older hosts instead of
    /// ending the session. Serde requires this to be the last variant.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ServerMsg {
    Hello {
        #[serde(default)]
        host_id: String,
        hostname: String,
        width: u32,
        height: u32,
        monitor: String,
        session_id: String,
        input_enabled: bool,
        /// Newer hosts accept [`ClientMsg::FitDisplay`]. Viewers must not ask
        /// older hosts, which would reject the unknown command.
        #[serde(default)]
        fit_display: bool,
        /// The host can type into the Windows sign-in and lock screens. Only
        /// the installed service agent can follow the secure desktop; portable
        /// hosts leave this false.
        #[serde(default)]
        secure_login: bool,
        /// The machine policy allows the host to generate Ctrl+Alt+Del.
        #[serde(default)]
        sas: bool,
        /// The host can exchange plain-text clipboard contents.
        #[serde(default)]
        clipboard: bool,
        /// The rDesk version the host is running. Empty for older hosts.
        #[serde(default)]
        host_version: String,
        /// Bearer credential for resuming this session without re-approval.
        /// Empty for older hosts, which cannot resume.
        #[serde(default)]
        resume_token: String,
        /// The host supports flow-controlled file transfer acknowledgements
        /// and pausing/resuming downloads.
        #[serde(default)]
        file_transfer_v2: bool,
        /// The host accepts batched upload chunks and can send batched
        /// download chunks with larger transfer chunks.
        #[serde(default)]
        file_transfer_v3: bool,
        /// Remote CLI available on this host: "PowerShell" on Windows, "bash"
        /// on Linux, or empty when the host cannot open one.
        #[serde(default)]
        shell: String,
        /// The host accepts [`ClientMsg::OpenTools`] for sessionless files/CLI.
        #[serde(default)]
        tools: bool,
    },
    Stats {
        fps: f32,
        kbps: f32,
        width: u32,
        height: u32,
        input_enabled: bool,
        /// Host-side capture and JPEG encode time, for diagnostics.
        #[serde(default)]
        capture_ms: f32,
        #[serde(default)]
        encode_ms: f32,
        /// The input worker is attached to the Winlogon/UAC desktop.
        #[serde(default)]
        secure: bool,
    },
    InputState {
        enabled: bool,
    },
    /// Sent once after `Start` when the viewer requested local-cursor mode.
    /// `enabled` is false when this host cannot decouple the pointer (for
    /// example the WGC fallback), in which case the pointer stays in frames.
    CursorMode {
        enabled: bool,
    },
    /// Live pointer shape for a viewer that draws the cursor itself.
    Cursor {
        shape: String,
    },
    /// Sent once after `Start` when the viewer understands dirty-region frames.
    StreamMode {
        partial: bool,
    },
    /// Sent when the host starts or stops a hardware H.264 stream. The codec
    /// string is the H.264 codec identifier (`avc1.…`).
    VideoMode {
        enabled: bool,
        #[serde(default)]
        codec: String,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
        #[serde(default)]
        generation: u16,
    },
    Pong {
        t: u64,
    },
    AccessDecision {
        accepted: bool,
        #[serde(default)]
        reason: String,
    },
    Info {
        message: String,
    },
    /// The host accepted or rejected a viewer-requested immediate update.
    UpdateResult {
        ok: bool,
        #[serde(default)]
        message: String,
    },
    /// The host accepted or rejected a viewer-requested machine restart.
    RestartResult {
        ok: bool,
        #[serde(default)]
        message: String,
    },
    /// The host accepted or rejected a viewer-requested Windows Update run.
    WindowsUpdateResult {
        ok: bool,
        #[serde(default)]
        message: String,
    },
    /// The host started the requested remote CLI.
    ShellStarted {
        shell: String,
    },
    /// UTF-8 output from the remote CLI.
    ShellOutput {
        data: String,
    },
    /// The remote CLI exited or failed to start.
    ShellExited {
        message: String,
    },
    /// The remote clipboard changed to this text.
    Clipboard {
        text: String,
    },
    /// One directory listing. `error` is empty on success.
    FileList {
        path: String,
        home: String,
        /// Browsable roots (drive letters on Windows) for the location bar.
        #[serde(default)]
        drives: Vec<String>,
        entries: Vec<FileEntry>,
        #[serde(default)]
        error: String,
    },
    /// Starts a download.
    FileStart {
        transfer_id: u64,
        name: String,
        size: u64,
    },
    /// One base64-encoded download chunk.
    FileChunk {
        transfer_id: u64,
        data: String,
    },
    /// A batch of base64-encoded download chunks for a v3 viewer.
    FileChunks {
        transfer_id: u64,
        chunks: Vec<String>,
    },
    /// Finishes a transfer. `error` is empty on success.
    FileDone {
        transfer_id: u64,
        #[serde(default)]
        error: String,
    },
    /// A create/delete/rename operation finished.
    FileOpDone {
        #[serde(default)]
        error: String,
    },
    /// The host's available displays and which one the viewer currently sees.
    /// Sent after `Start` and again after a viewer display switch.
    Displays {
        displays: Vec<DisplayInfo>,
        selected: usize,
    },
    Error {
        message: String,
    },
    Bye {
        reason: String,
    },
    /// Messages added by newer hosts are ignored by older viewers instead of
    /// ending the session. Serde requires this to be the last variant.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy)]
pub struct CaptureSettings {
    pub fps: u8,
    pub quality: u8,
    pub max_width: u16,
}

impl CaptureSettings {
    pub fn clamped(fps: u8, quality: u8, max_width: u16) -> Self {
        Self {
            fps: fps.clamp(5, 30),
            quality: quality.clamp(30, 90),
            max_width: max_width.clamp(640, 3840),
        }
    }

    pub fn preset(name: &str) -> Self {
        // All presets run at 30 fps: motion smoothness matters more than a
        // bulky frame. Speed wins bandwidth/CPU back through resolution and
        // JPEG quality, not by sending fewer frames.
        match name {
            "speed" => Self::clamped(30, 52, 1600),
            "quality" => Self::clamped(30, 80, 1920),
            _ => Self::clamped(30, 62, 1600),
        }
    }

}

pub struct Frame {
    pub jpeg: Vec<u8>,
    /// One or more dirty-region crops. Empty for full frames and for the
    /// single-crop form, which keeps the first partial release compatible.
    pub regions: Vec<FrameRegion>,
    /// Encoded image size (full frame) or crop size (single partial frame).
    pub width: u32,
    pub height: u32,
    /// Crop origin and screen size. Full frames use 0,0 and the screen size.
    pub x: u32,
    pub y: u32,
    pub screen_width: u32,
    pub screen_height: u32,
    pub partial: bool,
    /// True when `jpeg` holds an Annex B H.264 access unit instead.
    pub video: bool,
    pub keyframe: bool,
    pub pts_ms: u64,
    /// Encoder generation. Frames from an older encoder are ignored after a
    /// codec switch so a stale keyframe cannot seed the new decoder.
    pub video_generation: u16,
}

pub struct FrameRegion {
    pub jpeg: Vec<u8>,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// One entry in a remote directory listing.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// Last-modified time in Unix milliseconds, or 0 when unavailable.
    pub modified_ms: u64,
}

/// Magic that starts the per-frame header in a partial-capable session.
pub const FRAME_MAGIC: u32 = 0x5244_4631; // "RDF1"
pub const FRAME_FLAG_PARTIAL: u8 = 1 << 0;
pub const FRAME_FLAG_MULTI: u8 = 1 << 1;
/// `magic u32 | flags u8 | reserved u8 | x u16 | y u16 | w u16 | h u16 |
/// screen_w u16 | screen_h u16`, all big-endian. A viewer that never asked for
/// partial frames gets raw JPEG records without this header, so the format is
/// self-describing and old peers keep working.
pub const FRAME_HEADER_LEN: usize = 18;

/// Magic for a hardware H.264 access unit.
pub const VIDEO_MAGIC: u32 = 0x5244_5631; // "RDV1"
pub const VIDEO_FLAG_KEYFRAME: u8 = 1 << 0;
/// `magic u32 | flags u8 | reserved u8 | pts_ms u32 | width u16 | height u16 |
/// generation u16`, followed by Annex B data.
pub const VIDEO_HEADER_LEN: usize = 16;

impl Frame {
    /// Binary record payload for a hardware H.264 access unit.
    pub fn video_payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(VIDEO_HEADER_LEN + self.jpeg.len());
        payload.extend_from_slice(&VIDEO_MAGIC.to_be_bytes());
        payload.push(if self.keyframe {
            VIDEO_FLAG_KEYFRAME
        } else {
            0
        });
        payload.push(0);
        payload.extend_from_slice(&(self.pts_ms.min(u32::MAX as u64) as u32).to_be_bytes());
        payload.extend_from_slice(&(self.width.min(u16::MAX as u32) as u16).to_be_bytes());
        payload.extend_from_slice(
            &(self.height.min(u16::MAX as u32) as u16).to_be_bytes(),
        );
        payload.extend_from_slice(&self.video_generation.to_be_bytes());
        payload.extend_from_slice(&self.jpeg);
        payload
    }

    /// Binary record payload: the optional header followed by the JPEG bytes.
    pub fn payload(&self, with_header: bool) -> std::borrow::Cow<'_, [u8]> {
        if !with_header {
            return std::borrow::Cow::Borrowed(&self.jpeg);
        }
        let multi = !self.regions.is_empty();
        let mut flags = if self.partial { FRAME_FLAG_PARTIAL } else { 0 };
        if multi {
            flags |= FRAME_FLAG_MULTI;
        }
        let mut payload = Vec::with_capacity(FRAME_HEADER_LEN + self.jpeg.len() + 2);
        payload.extend_from_slice(&FRAME_MAGIC.to_be_bytes());
        payload.push(flags);
        payload.push(0);
        let header_rect = if multi {
            (0, 0, 0, 0)
        } else {
            (self.x, self.y, self.width, self.height)
        };
        for value in [
            header_rect.0,
            header_rect.1,
            header_rect.2,
            header_rect.3,
            self.screen_width,
            self.screen_height,
        ] {
            payload.extend_from_slice(&(value.min(u16::MAX as u32) as u16).to_be_bytes());
        }
        if multi {
            payload.extend_from_slice(&(self.regions.len().min(u16::MAX as usize) as u16).to_be_bytes());
            for region in &self.regions {
                for value in [region.x, region.y, region.width, region.height] {
                    payload
                        .extend_from_slice(&(value.min(u16::MAX as u32) as u16).to_be_bytes());
                }
                payload.extend_from_slice(&(region.jpeg.len() as u32).to_be_bytes());
                payload.extend_from_slice(&region.jpeg);
            }
        } else {
            payload.extend_from_slice(&self.jpeg);
        }
        std::borrow::Cow::Owned(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_json_is_camel_case_and_tagged() {
        let msg = ClientMsg::Button {
            button: MouseButton::Left,
            down: true,
            x: 0.25,
            y: 0.75,
        };
        let value = serde_json::to_value(&msg).unwrap();
        assert_eq!(value["t"], "button");
        assert_eq!(value["button"], "left");
        assert_eq!(value["down"], true);
        let back: ClientMsg = serde_json::from_value(value).unwrap();
        assert!(matches!(back, ClientMsg::Button { down: true, .. }));
    }

    #[test]
    fn settings_are_clamped() {
        let s = CaptureSettings::clamped(200, 1, 100);
        assert_eq!((s.fps, s.quality, s.max_width), (30, 30, 640));
    }

    #[test]
    fn unknown_client_commands_are_ignored() {
        let msg: ClientMsg = serde_json::from_str(r#"{"t":"future_command","x":1}"#).unwrap();
        assert!(matches!(msg, ClientMsg::Unknown));
    }

    #[test]
    fn unknown_server_messages_are_ignored() {
        let msg: ServerMsg = serde_json::from_str(r#"{"type":"future_server","x":1}"#).unwrap();
        assert!(matches!(msg, ServerMsg::Unknown));
    }

    #[test]
    fn hello_from_an_older_host_does_not_advertise_display_fitting() {
        let msg: ServerMsg = serde_json::from_str(
            r#"{"type":"hello","hostname":"pc","width":1920,"height":1080,"monitor":"Display 1","sessionId":"abc","inputEnabled":true}"#,
        )
        .unwrap();
        match msg {
            ServerMsg::Hello {
                fit_display,
                secure_login,
                sas,
                host_version,
                resume_token,
                file_transfer_v2,
                file_transfer_v3,
                ..
            } => {
                assert!(!fit_display);
                assert!(!secure_login);
                assert!(!sas);
                assert!(host_version.is_empty());
                assert!(resume_token.is_empty());
                assert!(!file_transfer_v2);
                assert!(!file_transfer_v3);
            }
            _ => panic!("expected a hello"),
        }
    }

    #[test]
    fn hello_advertises_secure_login_and_sas_in_camel_case() {
        let msg = ServerMsg::Hello {
            host_id: "123456789".to_string(),
            hostname: "pc".to_string(),
            width: 1920,
            height: 1080,
            monitor: "Display 1".to_string(),
            session_id: "abc".to_string(),
            input_enabled: true,
            fit_display: true,
            secure_login: true,
            sas: true,
            clipboard: true,
            host_version: "0.3.51".to_string(),
            resume_token: "v1.token".to_string(),
            file_transfer_v2: true,
            file_transfer_v3: true,
            shell: "bash".to_string(),
            tools: true,
        };
        let value = serde_json::to_value(&msg).unwrap();
        assert_eq!(value["secureLogin"], true);
        assert_eq!(value["sas"], true);
        assert_eq!(value["clipboard"], true);
        assert_eq!(value["hostVersion"], "0.3.51");
        assert_eq!(value["resumeToken"], "v1.token");
        assert_eq!(value["fileTransferV2"], true);
        assert_eq!(value["fileTransferV3"], true);
        assert_eq!(value["shell"], "bash");
        assert_eq!(value["tools"], true);
    }

    #[test]
    fn open_tools_command_round_trips() {
        let msg: ClientMsg = serde_json::from_str(r#"{"t":"open_tools"}"#).unwrap();
        assert!(matches!(msg, ClientMsg::OpenTools));
    }

    #[test]
    fn remote_update_command_and_result_round_trip() {
        let msg: ClientMsg = serde_json::from_str(r#"{"t":"remote_update"}"#).unwrap();
        assert!(matches!(msg, ClientMsg::RemoteUpdate));
        let result = ServerMsg::UpdateResult {
            ok: true,
            message: "Updating".to_string(),
        };
        let value = serde_json::to_value(&result).unwrap();
        assert_eq!(value["type"], "update_result");
        assert_eq!(value["ok"], true);
        assert_eq!(value["message"], "Updating");
    }

    #[test]
    fn shell_commands_and_output_round_trip() {
        let start: ClientMsg = serde_json::from_str(r#"{"t":"shell_start"}"#).unwrap();
        assert!(matches!(start, ClientMsg::ShellStart));
        let input: ClientMsg =
            serde_json::from_str(r#"{"t":"shell_input","data":"dir\n"}"#).unwrap();
        assert!(matches!(input, ClientMsg::ShellInput { data } if data == "dir\n"));
        let stop: ClientMsg = serde_json::from_str(r#"{"t":"shell_stop"}"#).unwrap();
        assert!(matches!(stop, ClientMsg::ShellStop));
        let eof: ClientMsg = serde_json::from_str(r#"{"t":"shell_eof"}"#).unwrap();
        assert!(matches!(eof, ClientMsg::ShellEof));
        let started = ServerMsg::ShellStarted {
            shell: "PowerShell".to_string(),
        };
        let value = serde_json::to_value(&started).unwrap();
        assert_eq!(value["type"], "shell_started");
        assert_eq!(value["shell"], "PowerShell");
        let output = ServerMsg::ShellOutput {
            data: "ok\n".to_string(),
        };
        let value = serde_json::to_value(&output).unwrap();
        assert_eq!(value["type"], "shell_output");
        assert_eq!(value["data"], "ok\n");
        let exited = ServerMsg::ShellExited {
            message: "PowerShell exited".to_string(),
        };
        let value = serde_json::to_value(&exited).unwrap();
        assert_eq!(value["type"], "shell_exited");
    }

    #[test]
    fn remote_restart_command_and_result_round_trip() {
        let msg: ClientMsg = serde_json::from_str(r#"{"t":"remote_restart"}"#).unwrap();
        assert!(matches!(msg, ClientMsg::RemoteRestart));
        let result = ServerMsg::RestartResult {
            ok: true,
            message: "Restarting".to_string(),
        };
        let value = serde_json::to_value(&result).unwrap();
        assert_eq!(value["type"], "restart_result");
        assert_eq!(value["ok"], true);
        assert_eq!(value["message"], "Restarting");
    }

    #[test]
    fn remote_windows_update_command_and_result_round_trip() {
        let msg: ClientMsg =
            serde_json::from_str(r#"{"t":"remote_windows_update"}"#).unwrap();
        assert!(matches!(msg, ClientMsg::RemoteWindowsUpdate));
        let result = ServerMsg::WindowsUpdateResult {
            ok: true,
            message: "Updating Windows".to_string(),
        };
        let value = serde_json::to_value(&result).unwrap();
        assert_eq!(value["type"], "windows_update_result");
        assert_eq!(value["ok"], true);
        assert_eq!(value["message"], "Updating Windows");
    }

    #[test]
    fn file_transfer_control_messages_round_trip() {        let pause: ClientMsg = serde_json::from_str(
            r#"{"t":"file_transfer_pause","transferId":7,"paused":true}"#,
        )
        .unwrap();
        assert!(matches!(
            pause,
            ClientMsg::FileTransferPause {
                transfer_id: 7,
                paused: true
            }
        ));
        let cancel: ClientMsg =
            serde_json::from_str(r#"{"t":"file_transfer_cancel","transferId":7}"#).unwrap();
        assert!(matches!(
            cancel,
            ClientMsg::FileTransferCancel { transfer_id: 7 }
        ));
        let ack: ClientMsg =
            serde_json::from_str(r#"{"t":"file_ack","transferId":7}"#).unwrap();
        assert!(matches!(ack, ClientMsg::FileAck { transfer_id: 7, count: 1 }));
        let batch_ack: ClientMsg =
            serde_json::from_str(r#"{"t":"file_ack","transferId":7,"count":2}"#).unwrap();
        assert!(matches!(
            batch_ack,
            ClientMsg::FileAck {
                transfer_id: 7,
                count: 2
            }
        ));
        let chunks: ClientMsg = serde_json::from_str(
            r#"{"t":"file_chunks","transferId":7,"chunks":["YQ==","Yg=="]}"#,
        )
        .unwrap();
        assert!(matches!(
            chunks,
            ClientMsg::FileChunks {
                transfer_id: 7,
                chunks
            } if chunks == vec!["YQ==".to_string(), "Yg==".to_string()]
        ));
        let download_chunks = ServerMsg::FileChunks {
            transfer_id: 7,
            chunks: vec!["YQ==".to_string()],
        };
        let value = serde_json::to_value(&download_chunks).unwrap();
        assert_eq!(value["type"], "file_chunks");
        assert_eq!(value["transferId"], 7);
        assert_eq!(value["chunks"][0], "YQ==");
        let start: ClientMsg =
            serde_json::from_str(r#"{"t":"start","fps":30,"quality":60,"maxWidth":1600}"#)
                .unwrap();
        match start {
            ClientMsg::Start {
                file_v2,
                file_v3,
                view_only,
                ..
            } => {
                assert!(!file_v2);
                assert!(!file_v3);
                assert!(!view_only);
            }
            _ => panic!("expected start"),
        }
        let view_only_start: ClientMsg = serde_json::from_str(
            r#"{"t":"start","fps":30,"quality":60,"maxWidth":1600,"viewOnly":true}"#,
        )
        .unwrap();
        assert!(matches!(
            view_only_start,
            ClientMsg::Start { view_only: true, .. }
        ));
        let view_only_toggle: ClientMsg =
            serde_json::from_str(r#"{"t":"set_view_only","enabled":true}"#).unwrap();
        assert!(matches!(
            view_only_toggle,
            ClientMsg::SetViewOnly { enabled: true }
        ));
    }

    #[test]
    fn display_selection_round_trips() {
        let select: ClientMsg =
            serde_json::from_str(r#"{"t":"select_display","index":1000}"#).unwrap();
        assert!(matches!(select, ClientMsg::SelectDisplay { index: 1000 }));
        let displays = ServerMsg::Displays {
            displays: vec![DisplayInfo {
                index: 0,
                name: r"\\.\DISPLAY1".to_string(),
                width: 1920,
                height: 1080,
                primary: true,
            }],
            selected: 0,
        };
        let value = serde_json::to_value(&displays).unwrap();
        assert_eq!(value["type"], "displays");
        assert_eq!(value["selected"], 0);
        assert_eq!(value["displays"][0]["index"], 0);
        assert_eq!(value["displays"][0]["primary"], true);
    }

    #[test]
    fn login_command_round_trips_and_defaults_safely() {
        let msg = ClientMsg::Login {
            username: "Alice".to_string(),
            password: "hunter2".to_string(),
            submit: true,
            sas: true,
            dismiss_lock: true,
        };
        let value = serde_json::to_value(&msg).unwrap();
        assert_eq!(value["t"], "login");
        assert_eq!(value["username"], "Alice");
        assert_eq!(value["submit"], true);
        assert_eq!(value["sas"], true);
        assert_eq!(value["dismissLock"], true);

        let minimal: ClientMsg = serde_json::from_str(r#"{"t":"login"}"#).unwrap();
        match minimal {
            ClientMsg::Login {
                username,
                password,
                submit,
                sas,
                dismiss_lock,
            } => {
                assert!(username.is_empty());
                assert!(password.is_empty());
                assert!(!submit);
                assert!(!sas);
                assert!(!dismiss_lock);
            }
            _ => panic!("expected a login"),
        }
    }

    #[test]
    fn type_and_sas_commands_parse() {
        let typed: ClientMsg = serde_json::from_str(r#"{"t":"type_text","text":"hi"}"#).unwrap();
        assert!(matches!(typed, ClientMsg::TypeText { text } if text == "hi"));
        let sas: ClientMsg = serde_json::from_str(r#"{"t":"send_sas"}"#).unwrap();
        assert!(matches!(sas, ClientMsg::SendSas));
    }

    #[test]
    fn fit_display_distinguishes_logical_from_physical_areas() {
        let old: ClientMsg =
            serde_json::from_str(r#"{"t":"fit_display","width":2400,"height":1500}"#).unwrap();
        assert!(
            matches!(old, ClientMsg::FitDisplay { width: 2400, height: 1500, logical } if !logical)
        );

        let new: ClientMsg = serde_json::from_str(
            r#"{"t":"fit_display","width":1600,"height":1000,"logical":true}"#,
        )
        .unwrap();
        assert!(matches!(new, ClientMsg::FitDisplay { logical, .. } if logical));
    }

    #[test]
    fn frame_header_is_self_describing() {
        let frame = Frame {
            jpeg: vec![0xFF, 0xD8, 0xFF],
            regions: Vec::new(),
            width: 320,
            height: 180,
            x: 40,
            y: 20,
            screen_width: 1920,
            screen_height: 1080,
            partial: true,
            video: false,
            keyframe: false,
            pts_ms: 0,
            video_generation: 0,
        };
        let payload = frame.payload(true);
        assert_eq!(payload.len(), FRAME_HEADER_LEN + frame.jpeg.len());
        assert_eq!(&payload[..4], &FRAME_MAGIC.to_be_bytes());
        assert_eq!(payload[4] & FRAME_FLAG_PARTIAL, FRAME_FLAG_PARTIAL);
        assert_eq!(u16::from_be_bytes([payload[6], payload[7]]), 40);
        assert_eq!(u16::from_be_bytes([payload[8], payload[9]]), 20);
        assert_eq!(u16::from_be_bytes([payload[10], payload[11]]), 320);
        assert_eq!(u16::from_be_bytes([payload[12], payload[13]]), 180);
        assert_eq!(u16::from_be_bytes([payload[14], payload[15]]), 1920);
        assert_eq!(u16::from_be_bytes([payload[16], payload[17]]), 1080);
        assert_eq!(&payload[FRAME_HEADER_LEN..], &frame.jpeg[..]);
    }

    #[test]
    fn sessions_without_partial_frames_keep_raw_jpeg() {
        let frame = Frame {
            jpeg: vec![0xFF, 0xD8],
            regions: Vec::new(),
            width: 10,
            height: 10,
            x: 0,
            y: 0,
            screen_width: 10,
            screen_height: 10,
            partial: false,
            video: false,
            keyframe: false,
            pts_ms: 0,
            video_generation: 0,
        };
        assert_eq!(&frame.payload(false)[..], &frame.jpeg[..]);
    }

    #[test]
    fn multi_region_frame_lists_each_crop() {
        let frame = Frame {
            jpeg: Vec::new(),
            regions: vec![FrameRegion {
                jpeg: vec![0xAA, 0xBB],
                x: 10,
                y: 20,
                width: 30,
                height: 40,
            }],
            width: 0,
            height: 0,
            x: 0,
            y: 0,
            screen_width: 1920,
            screen_height: 1080,
            partial: true,
            video: false,
            keyframe: false,
            pts_ms: 0,
            video_generation: 0,
        };
        let payload = frame.payload(true);
        assert_eq!(&payload[..4], &FRAME_MAGIC.to_be_bytes());
        assert_eq!(payload[4] & FRAME_FLAG_PARTIAL, FRAME_FLAG_PARTIAL);
        assert_eq!(payload[4] & FRAME_FLAG_MULTI, FRAME_FLAG_MULTI);
        assert_eq!(u16::from_be_bytes([payload[18], payload[19]]), 1);
        assert_eq!(u16::from_be_bytes([payload[20], payload[21]]), 10);
        assert_eq!(u16::from_be_bytes([payload[22], payload[23]]), 20);
        assert_eq!(u16::from_be_bytes([payload[24], payload[25]]), 30);
        assert_eq!(u16::from_be_bytes([payload[26], payload[27]]), 40);
        assert_eq!(
            u32::from_be_bytes([payload[28], payload[29], payload[30], payload[31]]),
            2
        );
        assert_eq!(&payload[32..], &[0xAA, 0xBB]);
    }

    #[test]
    fn video_frame_header_carries_keyframe_and_pts() {
        let frame = Frame {
            jpeg: vec![0x00, 0x00, 0x00, 0x01, 0x65],
            regions: Vec::new(),
            width: 1280,
            height: 720,
            x: 0,
            y: 0,
            screen_width: 1920,
            screen_height: 1080,
            partial: false,
            video: true,
            keyframe: true,
            pts_ms: 1234,
            video_generation: 7,
        };
        let payload = frame.video_payload();
        assert_eq!(&payload[..4], &VIDEO_MAGIC.to_be_bytes());
        assert_eq!(payload[4] & VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_KEYFRAME);
        assert_eq!(
            u32::from_be_bytes([payload[6], payload[7], payload[8], payload[9]]),
            1234
        );
        assert_eq!(u16::from_be_bytes([payload[10], payload[11]]), 1280);
        assert_eq!(u16::from_be_bytes([payload[12], payload[13]]), 720);
        assert_eq!(u16::from_be_bytes([payload[14], payload[15]]), 7);
        assert_eq!(&payload[VIDEO_HEADER_LEN..], &frame.jpeg[..]);
    }
}
