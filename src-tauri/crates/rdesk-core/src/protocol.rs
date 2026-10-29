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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ClientMsg {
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
    /// viewer's available area. Width and height are physical pixels.
    FitDisplay {
        width: u32,
        height: u32,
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
    },
    /// Brings up the Windows secure attention sequence (Ctrl+Alt+Del).
    SendSas,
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
    Error {
        message: String,
    },
    Bye {
        reason: String,
    },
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
            "speed" => Self::clamped(30, 40, 1280),
            "quality" => Self::clamped(30, 80, 1920),
            _ => Self::clamped(30, 62, 1600),
        }
    }

}

pub struct Frame {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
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
                ..
            } => {
                assert!(!fit_display);
                assert!(!secure_login);
                assert!(!sas);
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
        };
        let value = serde_json::to_value(&msg).unwrap();
        assert_eq!(value["secureLogin"], true);
        assert_eq!(value["sas"], true);
    }

    #[test]
    fn login_command_round_trips_and_defaults_safely() {
        let msg = ClientMsg::Login {
            username: "Alice".to_string(),
            password: "hunter2".to_string(),
            submit: true,
            sas: true,
        };
        let value = serde_json::to_value(&msg).unwrap();
        assert_eq!(value["t"], "login");
        assert_eq!(value["username"], "Alice");
        assert_eq!(value["submit"], true);
        assert_eq!(value["sas"], true);

        let minimal: ClientMsg = serde_json::from_str(r#"{"t":"login"}"#).unwrap();
        match minimal {
            ClientMsg::Login {
                username,
                password,
                submit,
                sas,
            } => {
                assert!(username.is_empty());
                assert!(password.is_empty());
                assert!(!submit);
                assert!(!sas);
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
}
