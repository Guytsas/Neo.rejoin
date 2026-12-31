use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

/// High-level category for Roblox ConnectionError and runtime failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorKind {
    None,
    Network,
    ServerClosed,
    LoadError,
    SessionError,
    FatalStop,
    Crash,
    Freeze,
    AppError,
}

impl ErrorKind {
    pub const fn label_vi(self) -> &'static str {
        match self {
            Self::None => "Bình thường",
            Self::Network => "Lỗi mạng",
            Self::ServerClosed => "Server đóng",
            Self::LoadError => "Lỗi tải game",
            Self::SessionError => "Lỗi phiên chơi",
            Self::FatalStop => "Cần kiểm tra tay",
            Self::Crash => "Game bị crash",
            Self::Freeze => "Game bị đứng",
            Self::AppError => "Lỗi ứng dụng",
        }
    }
}

/// Recovery action taken by the state machine when an error is confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorAction {
    Ignore,
    RetryShort,
    RetryBackoff,
    PauseWarn,
}

/// Classification record for an official ConnectionError entry or synthetic failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Classification {
    pub code: i32,
    pub enum_name: String,
    pub kind: ErrorKind,
    pub action: ErrorAction,
    pub base_delay_ms: u64,
    pub max_retries: u32,
    pub label_vi: String,
}

impl Classification {
    pub fn display_tag(&self) -> String {
        if self.code > 0 {
            format!("{} ({})", self.kind.label_vi(), self.code)
        } else {
            self.kind.label_vi().to_string()
        }
    }

    pub fn from_static(spec: &StaticEntry) -> Self {
        Self {
            code: spec.code,
            enum_name: spec.enum_name.to_string(),
            kind: spec.kind,
            action: spec.action,
            base_delay_ms: spec.base_delay_ms,
            max_retries: spec.max_retries,
            label_vi: spec.label_vi.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StaticEntry {
    pub code: i32,
    pub enum_name: &'static str,
    pub kind: ErrorKind,
    pub action: ErrorAction,
    pub base_delay_ms: u64,
    pub max_retries: u32,
    pub label_vi: &'static str,
}

/// Exact 114 official ConnectionError items from:
/// https://robloxapi.github.io/ref/enum/ConnectionError.html
/// (ConnectErrors: 11, DisconnectErrors: 65 [283 omitted], PlacelaunchErrors: 23,
///  TeleportErrors: 8, TransportErrors: 7; total = 114)
pub const OFFICIAL_ENTRIES: &[StaticEntry] = &[
    // ConnectErrors (0..10, 11 items)
    StaticEntry { code: 0, enum_name: "OK", kind: ErrorKind::None, action: ErrorAction::Ignore, base_delay_ms: 0, max_retries: 0, label_vi: "OK" },
    StaticEntry { code: 1, enum_name: "Unknown", kind: ErrorKind::Network, action: ErrorAction::RetryBackoff, base_delay_ms: 15_000, max_retries: 4, label_vi: "Lỗi kết nối không rõ" },
    StaticEntry { code: 2, enum_name: "ConnectErrors", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 4, label_vi: "Lỗi kết nối (ConnectErrors)" },
    StaticEntry { code: 3, enum_name: "AlreadyConnected", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 4, label_vi: "Đang có kết nối cũ" },
    StaticEntry { code: 4, enum_name: "NoFreeIncomingConnections", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 25_000, max_retries: 4, label_vi: "Server hết slot kết nối" },
    StaticEntry { code: 5, enum_name: "ConnectionBanned", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Tài khoản/kết nối bị chặn" },
    StaticEntry { code: 6, enum_name: "InvalidPassword", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Sai mật khẩu server" },
    StaticEntry { code: 7, enum_name: "IncompatibleProtocolVersion", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Sai phiên bản Roblox" },
    StaticEntry { code: 8, enum_name: "IPRecentlyConnected", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 30_000, max_retries: 4, label_vi: "IP vừa kết nối, chờ thử lại" },
    StaticEntry { code: 9, enum_name: "OurSystemRequiresSecurity", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Yêu cầu bảo mật hệ thống" },
    StaticEntry { code: 10, enum_name: "SecurityKeyMismatch", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 3, label_vi: "Lệch khóa bảo mật" },

    // DisconnectErrors (256..321, 65 items — note 283 does not exist)
    StaticEntry { code: 256, enum_name: "DisconnectErrors", kind: ErrorKind::Network, action: ErrorAction::RetryBackoff, base_delay_ms: 15_000, max_retries: 4, label_vi: "Lỗi ngắt kết nối" },
    StaticEntry { code: 257, enum_name: "DisconnectBadhash", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 3, label_vi: "Lỗi hash tải game" },
    StaticEntry { code: 258, enum_name: "DisconnectSecurityKeyMismatch", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 3, label_vi: "Lệch security key" },
    StaticEntry { code: 259, enum_name: "DisconnectProtocolMismatch", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Lệch giao thức (cần cập nhật app)" },
    StaticEntry { code: 260, enum_name: "DisconnectReceivePacketError", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 8_000, max_retries: 5, label_vi: "Lỗi nhận gói tin" },
    StaticEntry { code: 261, enum_name: "DisconnectReceivePacketStreamError", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 8_000, max_retries: 5, label_vi: "Lỗi luồng nhận gói tin" },
    StaticEntry { code: 262, enum_name: "DisconnectSendPacketError", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 8_000, max_retries: 5, label_vi: "Lỗi gửi gói tin" },
    StaticEntry { code: 263, enum_name: "DisconnectIllegalTeleport", kind: ErrorKind::SessionError, action: ErrorAction::RetryBackoff, base_delay_ms: 25_000, max_retries: 3, label_vi: "Teleport không hợp lệ" },
    StaticEntry { code: 264, enum_name: "DisconnectDuplicatePlayer", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Tài khoản đăng nhập nơi khác" },
    StaticEntry { code: 265, enum_name: "DisconnectDuplicateTicket", kind: ErrorKind::SessionError, action: ErrorAction::RetryBackoff, base_delay_ms: 30_000, max_retries: 2, label_vi: "Trùng ticket phiên chơi" },
    StaticEntry { code: 266, enum_name: "DisconnectTimeout", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 10_000, max_retries: 6, label_vi: "Hết thời gian kết nối" },
    StaticEntry { code: 267, enum_name: "DisconnectLuaKick", kind: ErrorKind::SessionError, action: ErrorAction::RetryBackoff, base_delay_ms: 45_000, max_retries: 2, label_vi: "Bị kick khỏi game" },
    StaticEntry { code: 268, enum_name: "DisconnectOnRemoteSysStats", kind: ErrorKind::SessionError, action: ErrorAction::RetryBackoff, base_delay_ms: 30_000, max_retries: 2, label_vi: "Bị ngắt do kiểm tra client" },
    StaticEntry { code: 269, enum_name: "DisconnectHashTimeout", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 4, label_vi: "Hết hạn xác thực hash" },
    StaticEntry { code: 270, enum_name: "DisconnectCloudEditKick", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Bị kick khỏi Cloud Edit" },
    StaticEntry { code: 271, enum_name: "DisconnectPlayerless", kind: ErrorKind::ServerClosed, action: ErrorAction::RetryShort, base_delay_ms: 15_000, max_retries: 5, label_vi: "Server không còn người chơi" },
    StaticEntry { code: 272, enum_name: "DisconnectNewSecurityKeyMismatch", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 3, label_vi: "Lệch security key mới" },
    StaticEntry { code: 273, enum_name: "DisconnectEvicted", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Bị đá do đăng nhập thiết bị khác" },
    StaticEntry { code: 274, enum_name: "DisconnectDevMaintenance", kind: ErrorKind::ServerClosed, action: ErrorAction::RetryBackoff, base_delay_ms: 90_000, max_retries: 3, label_vi: "Game đang bảo trì" },
    StaticEntry { code: 275, enum_name: "DisconnectRobloxMaintenance", kind: ErrorKind::ServerClosed, action: ErrorAction::RetryBackoff, base_delay_ms: 120_000, max_retries: 3, label_vi: "Roblox đang bảo trì" },
    StaticEntry { code: 276, enum_name: "DisconnectRejoin", kind: ErrorKind::SessionError, action: ErrorAction::RetryShort, base_delay_ms: 8_000, max_retries: 5, label_vi: "Yêu cầu vào lại game" },
    StaticEntry { code: 277, enum_name: "DisconnectConnectionLost", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 8_000, max_retries: 6, label_vi: "Mất kết nối tới server" },
    StaticEntry { code: 278, enum_name: "DisconnectIdle", kind: ErrorKind::SessionError, action: ErrorAction::RetryShort, base_delay_ms: 8_000, max_retries: 8, label_vi: "Bị kick do AFK quá lâu" },
    StaticEntry { code: 279, enum_name: "DisconnectRaknetErrors", kind: ErrorKind::Network, action: ErrorAction::RetryBackoff, base_delay_ms: 15_000, max_retries: 6, label_vi: "Không kết nối được server (RakNet)" },
    StaticEntry { code: 280, enum_name: "DisconnectWrongVersion", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Sai phiên bản Roblox, cần cập nhật" },
    StaticEntry { code: 281, enum_name: "DisconnectBySecurityPolicy", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Chặn bởi chính sách bảo mật" },
    StaticEntry { code: 282, enum_name: "DisconnectBlockedIP", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "IP bị chặn" },
    StaticEntry { code: 284, enum_name: "DisconnectClientFailure", kind: ErrorKind::AppError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 3, label_vi: "Lỗi client nội bộ" },
    StaticEntry { code: 285, enum_name: "DisconnectClientRequest", kind: ErrorKind::None, action: ErrorAction::Ignore, base_delay_ms: 0, max_retries: 0, label_vi: "Client chủ động rời/chuyển server" },
    StaticEntry { code: 286, enum_name: "DisconnectPrivateServerKickout", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Bị đẩy khỏi private server" },
    StaticEntry { code: 287, enum_name: "DisconnectModeratedGame", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Game đang bị kiểm duyệt" },
    StaticEntry { code: 288, enum_name: "ServerShutdown", kind: ErrorKind::ServerClosed, action: ErrorAction::RetryShort, base_delay_ms: 15_000, max_retries: 6, label_vi: "Server đã đóng" },
    StaticEntry { code: 289, enum_name: "ServerOutOfMemory", kind: ErrorKind::ServerClosed, action: ErrorAction::RetryShort, base_delay_ms: 20_000, max_retries: 5, label_vi: "Server tràn bộ nhớ" },
    StaticEntry { code: 290, enum_name: "ReplicatorTimeout", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 12_000, max_retries: 6, label_vi: "Mất đồng bộ server (timeout)" },
    StaticEntry { code: 291, enum_name: "PlayerRemoved", kind: ErrorKind::SessionError, action: ErrorAction::RetryShort, base_delay_ms: 10_000, max_retries: 5, label_vi: "Nhân vật đã bị đưa khỏi server" },
    StaticEntry { code: 292, enum_name: "DisconnectOutOfMemoryKeepPlayingLeave", kind: ErrorKind::AppError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 4, label_vi: "Tràn bộ nhớ trong game" },
    StaticEntry { code: 293, enum_name: "DisconnectRomarkEndOfTest", kind: ErrorKind::ServerClosed, action: ErrorAction::RetryBackoff, base_delay_ms: 30_000, max_retries: 2, label_vi: "Phiên test kết thúc" },
    StaticEntry { code: 294, enum_name: "DisconnectCollaboratorPermissionRevoked", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Mất quyền collaborator" },
    StaticEntry { code: 295, enum_name: "DisconnectCollaboratorUnderage", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Giới hạn độ tuổi collaborator" },
    StaticEntry { code: 296, enum_name: "NetworkInternal", kind: ErrorKind::Network, action: ErrorAction::RetryBackoff, base_delay_ms: 15_000, max_retries: 5, label_vi: "Lỗi mạng nội bộ" },
    StaticEntry { code: 297, enum_name: "NetworkSend", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 10_000, max_retries: 5, label_vi: "Lỗi gửi dữ liệu mạng" },
    StaticEntry { code: 298, enum_name: "NetworkTimeout", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 12_000, max_retries: 6, label_vi: "Mạng timeout" },
    StaticEntry { code: 299, enum_name: "NetworkMisbehavior", kind: ErrorKind::Network, action: ErrorAction::RetryBackoff, base_delay_ms: 25_000, max_retries: 3, label_vi: "Bất thường gói tin mạng" },
    StaticEntry { code: 300, enum_name: "NetworkSecurity", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Lỗi bảo mật mạng" },
    StaticEntry { code: 301, enum_name: "ReplacementReady", kind: ErrorKind::None, action: ErrorAction::Ignore, base_delay_ms: 0, max_retries: 0, label_vi: "Đang thay thế phiên" },
    StaticEntry { code: 302, enum_name: "ServerEmpty", kind: ErrorKind::ServerClosed, action: ErrorAction::RetryShort, base_delay_ms: 15_000, max_retries: 5, label_vi: "Server trống" },
    StaticEntry { code: 303, enum_name: "PhantomFreeze", kind: ErrorKind::Freeze, action: ErrorAction::RetryBackoff, base_delay_ms: 15_000, max_retries: 4, label_vi: "Treo phiên (PhantomFreeze)" },
    StaticEntry { code: 304, enum_name: "AndroidAnticheatKick", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Bị anti-cheat Android kick" },
    StaticEntry { code: 305, enum_name: "AndroidEmulatorKick", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Bị chặn giả lập Android" },
    StaticEntry { code: 306, enum_name: "AndroidRootedKick", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Bị chặn thiết bị root" },
    StaticEntry { code: 307, enum_name: "ScreentimeLockoutKick", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Giới hạn thời gian màn hình" },
    StaticEntry { code: 308, enum_name: "DisconnectionNotification", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 12_000, max_retries: 5, label_vi: "Thông báo ngắt kết nối" },
    StaticEntry { code: 309, enum_name: "DisconnectVerboselyModeratedGame", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Game bị kiểm duyệt/đóng" },
    StaticEntry { code: 310, enum_name: "DisconnectCollaboratorNotAgeVerified", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Collaborator chưa xác minh độ tuổi" },
    StaticEntry { code: 311, enum_name: "DisconnectCollaboratorTrustedConnectionsRequired", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Cần kết nối tin cậy (collaborator)" },
    StaticEntry { code: 312, enum_name: "DisconnectCollaboratorOwnerActionRequired", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Cần chủ game xử lý quyền collaborator" },
    StaticEntry { code: 313, enum_name: "DisconnectCollaboratorTooManyCollaborators", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Quá nhiều collaborator" },
    StaticEntry { code: 314, enum_name: "DisconnectCollaboratorUnknownError", kind: ErrorKind::SessionError, action: ErrorAction::RetryBackoff, base_delay_ms: 30_000, max_retries: 2, label_vi: "Lỗi collaborator không rõ" },
    StaticEntry { code: 315, enum_name: "DisconnectCollaboratorRequestedEviction", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Bị chủ game đẩy khỏi collaborator" },
    StaticEntry { code: 316, enum_name: "DisconnectCollaboratorTrustedConnectionsRequiredPC", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Cần kết nối tin cậy trên PC (collaborator)" },
    StaticEntry { code: 317, enum_name: "DisconnectRemoteAttestationUnsupported", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Thiết bị không hỗ trợ xác thực Android" },
    StaticEntry { code: 318, enum_name: "DisconnectRemoteAttestationGeneralFailure", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Lỗi xác thực thiết bị Android" },
    StaticEntry { code: 319, enum_name: "DisconnectRemoteAttestationTimeout", kind: ErrorKind::Network, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 3, label_vi: "Hết thời gian xác thực thiết bị Android" },
    StaticEntry { code: 320, enum_name: "DisconnectRemoteAttestationOSOutOfDate", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Hệ điều hành Android quá cũ" },
    StaticEntry { code: 321, enum_name: "DisconnectRemoteAttestationBootValidationFailure", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Lỗi kiểm tra boot thiết bị Android" },

    // PlacelaunchErrors (512..611, 23 items)
    StaticEntry { code: 512, enum_name: "PlacelaunchErrors", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 4, label_vi: "Lỗi khởi tạo vào game" },
    StaticEntry { code: 515, enum_name: "PlacelaunchDisabled", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Game đang tắt" },
    StaticEntry { code: 516, enum_name: "PlacelaunchError", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 4, label_vi: "Lỗi vào game" },
    StaticEntry { code: 517, enum_name: "PlacelaunchGameEnded", kind: ErrorKind::ServerClosed, action: ErrorAction::RetryShort, base_delay_ms: 15_000, max_retries: 5, label_vi: "Server đã kết thúc" },
    StaticEntry { code: 518, enum_name: "PlacelaunchGameFull", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 25_000, max_retries: 5, label_vi: "Server đã đầy" },
    StaticEntry { code: 522, enum_name: "PlacelaunchUserLeft", kind: ErrorKind::SessionError, action: ErrorAction::RetryShort, base_delay_ms: 15_000, max_retries: 4, label_vi: "Phiên người dùng đã rời" },
    StaticEntry { code: 523, enum_name: "PlacelaunchRestricted", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Tài khoản/game bị hạn chế" },
    StaticEntry { code: 524, enum_name: "PlacelaunchUnauthorized", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Không có quyền vào game (kiểm tra đăng nhập)" },
    StaticEntry { code: 525, enum_name: "PlacelaunchFlooded", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 45_000, max_retries: 4, label_vi: "Gửi yêu cầu quá nhanh (flooded)" },
    StaticEntry { code: 526, enum_name: "PlacelaunchHashExpired", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 4, label_vi: "Hash vào game hết hạn" },
    StaticEntry { code: 527, enum_name: "PlacelaunchHashException", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 4, label_vi: "Lỗi hash vào game" },
    StaticEntry { code: 528, enum_name: "PlacelaunchPartyCannotFit", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 25_000, max_retries: 3, label_vi: "Không đủ chỗ cho nhóm" },
    StaticEntry { code: 529, enum_name: "PlacelaunchHttpError", kind: ErrorKind::Network, action: ErrorAction::RetryBackoff, base_delay_ms: 30_000, max_retries: 5, label_vi: "Lỗi HTTP/máy chủ Roblox (529)" },
    StaticEntry { code: 533, enum_name: "PlacelaunchUserPrivacyUnauthorized", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Giới hạn quyền riêng tư" },
    StaticEntry { code: 541, enum_name: "PlacelaunchVipOwnerNotPresent", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Chủ VIP server không có mặt" },
    StaticEntry { code: 542, enum_name: "PlacelaunchAgeVerificationRequired", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Cần xác minh độ tuổi" },
    StaticEntry { code: 543, enum_name: "PlacelaunchParentalApprovalRequired", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Cần phụ huynh phê duyệt" },
    StaticEntry { code: 544, enum_name: "PlacelaunchCoreGated", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Bị chặn điều kiện vào game" },
    StaticEntry { code: 545, enum_name: "PlacelaunchCollaborationCoreGated", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Bị chặn quyền cộng tác" },
    StaticEntry { code: 600, enum_name: "PlacelaunchCreatorBan", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Bị ban bởi chủ game" },
    StaticEntry { code: 601, enum_name: "PlacelaunchDeviceBlock", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Thiết bị bị chặn" },
    StaticEntry { code: 610, enum_name: "PlacelaunchCustomMessage", kind: ErrorKind::SessionError, action: ErrorAction::RetryBackoff, base_delay_ms: 30_000, max_retries: 2, label_vi: "Game từ chối vào (thông báo riêng)" },
    StaticEntry { code: 611, enum_name: "PlacelaunchOtherError", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 25_000, max_retries: 4, label_vi: "Lỗi vào game khác" },

    // TeleportErrors (768..775, 8 items)
    StaticEntry { code: 768, enum_name: "TeleportErrors", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 4, label_vi: "Lỗi teleport" },
    StaticEntry { code: 769, enum_name: "TeleportFailure", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 4, label_vi: "Teleport thất bại" },
    StaticEntry { code: 770, enum_name: "TeleportGameNotFound", kind: ErrorKind::FatalStop, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Không tìm thấy game/place" },
    StaticEntry { code: 771, enum_name: "TeleportGameEnded", kind: ErrorKind::ServerClosed, action: ErrorAction::RetryShort, base_delay_ms: 15_000, max_retries: 5, label_vi: "Server đích đã đóng" },
    StaticEntry { code: 772, enum_name: "TeleportGameFull", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 25_000, max_retries: 4, label_vi: "Server đích đã đầy" },
    StaticEntry { code: 773, enum_name: "TeleportUnauthorized", kind: ErrorKind::SessionError, action: ErrorAction::PauseWarn, base_delay_ms: 0, max_retries: 0, label_vi: "Không có quyền teleport" },
    StaticEntry { code: 774, enum_name: "TeleportFlooded", kind: ErrorKind::LoadError, action: ErrorAction::RetryBackoff, base_delay_ms: 45_000, max_retries: 4, label_vi: "Teleport quá nhanh (flooded)" },
    StaticEntry { code: 775, enum_name: "TeleportIsTeleporting", kind: ErrorKind::None, action: ErrorAction::Ignore, base_delay_ms: 0, max_retries: 0, label_vi: "Đang teleport" },

    // TransportErrors (1024..1030, 7 items)
    StaticEntry { code: 1024, enum_name: "TransportErrors", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 12_000, max_retries: 6, label_vi: "Lỗi tầng truyền tải" },
    StaticEntry { code: 1025, enum_name: "DisconnectTransportIoError", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 12_000, max_retries: 6, label_vi: "Lỗi I/O mạng" },
    StaticEntry { code: 1026, enum_name: "DisconnectTransportIoInternetError", kind: ErrorKind::Network, action: ErrorAction::RetryBackoff, base_delay_ms: 20_000, max_retries: 6, label_vi: "Mất kết nối Internet" },
    StaticEntry { code: 1027, enum_name: "DisconnectTransportProtocolError", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 12_000, max_retries: 5, label_vi: "Lỗi giao thức truyền tải" },
    StaticEntry { code: 1028, enum_name: "DisconnectTransportNgtcp2Error", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 12_000, max_retries: 5, label_vi: "Lỗi QUIC/ngtcp2" },
    StaticEntry { code: 1029, enum_name: "DisconnectTransportQuicError", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 12_000, max_retries: 5, label_vi: "Lỗi kết nối QUIC" },
    StaticEntry { code: 1030, enum_name: "DisconnectTransportRnaError", kind: ErrorKind::Network, action: ErrorAction::RetryShort, base_delay_ms: 12_000, max_retries: 5, label_vi: "Lỗi mạng RNA" },
];

/// Legacy & removed aliases (name-only lookup; must NOT overwrite numeric BY_CODE).
pub const LEGACY_ALIASES: &[(&str, i32)] = &[
    ("DisconnectNoResponse", 279),
    ("DisconnectOutOfMemory", 292),
    ("DisconnectOutOfMemoryExitContinue", 292),
    ("DisconnectOutOfMemoryKeepPlayingExit", 292),
    ("PlacelauchError", 516),
];

pub const OK_IGNORE: StaticEntry = StaticEntry {
    code: 0,
    enum_name: "OK",
    kind: ErrorKind::None,
    action: ErrorAction::Ignore,
    base_delay_ms: 0,
    max_retries: 0,
    label_vi: "Bình thường",
};

pub const CRASH_DEFAULT: StaticEntry = StaticEntry {
    code: -1,
    enum_name: "ProcessExited",
    kind: ErrorKind::Crash,
    action: ErrorAction::RetryBackoff,
    base_delay_ms: 8_000,
    max_retries: 5,
    label_vi: "Game bị văng (crash)",
};

pub const FREEZE_ANR: StaticEntry = StaticEntry {
    code: -2,
    enum_name: "AndroidANR",
    kind: ErrorKind::Freeze,
    action: ErrorAction::RetryBackoff,
    base_delay_ms: 10_000,
    max_retries: 4,
    label_vi: "Game bị đơ (ANR)",
};

pub const FREEZE_CPU: StaticEntry = StaticEntry {
    code: -3,
    enum_name: "CpuStalled",
    kind: ErrorKind::Freeze,
    action: ErrorAction::RetryBackoff,
    base_delay_ms: 10_000,
    max_retries: 4,
    label_vi: "Game đứng hình",
};

pub const LOAD_TIMEOUT: StaticEntry = StaticEntry {
    code: -4,
    enum_name: "LoadTimeout",
    kind: ErrorKind::LoadError,
    action: ErrorAction::RetryBackoff,
    base_delay_ms: 20_000,
    max_retries: 4,
    label_vi: "Tải game quá thời gian",
};

pub const POPUP_GENERIC: StaticEntry = StaticEntry {
    code: -5,
    enum_name: "PopupDetected",
    kind: ErrorKind::AppError,
    action: ErrorAction::RetryBackoff,
    base_delay_ms: 12_000,
    max_retries: 4,
    label_vi: "Bảng lỗi trên màn hình",
};

pub const LAUNCH_ERROR: StaticEntry = StaticEntry {
    code: -6,
    enum_name: "LaunchError",
    kind: ErrorKind::AppError,
    action: ErrorAction::RetryBackoff,
    base_delay_ms: 20_000,
    max_retries: 3,
    label_vi: "Không khởi chạy được clone",
};

pub const PKG_MISSING: StaticEntry = StaticEntry {
    code: -7,
    enum_name: "PackageMissing",
    kind: ErrorKind::FatalStop,
    action: ErrorAction::PauseWarn,
    base_delay_ms: 0,
    max_retries: 0,
    label_vi: "Package đã bị gỡ",
};

pub const NETWORK_GENERIC: StaticEntry = StaticEntry {
    code: -8,
    enum_name: "ConnectionLost",
    kind: ErrorKind::Network,
    action: ErrorAction::RetryBackoff,
    base_delay_ms: 15_000,
    max_retries: 6,
    label_vi: "Mất kết nối mạng",
};

pub const UNKNOWN_ERROR_CODE: StaticEntry = StaticEntry {
    code: -9,
    enum_name: "UnknownErrorCode",
    kind: ErrorKind::LoadError,
    action: ErrorAction::RetryBackoff,
    base_delay_ms: 20_000,
    max_retries: 3,
    label_vi: "Lỗi game chưa xác định mã",
};

struct Tables {
    by_code: HashMap<i32, &'static StaticEntry>,
    name_to_code: HashMap<String, i32>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut by_code = HashMap::with_capacity(OFFICIAL_ENTRIES.len());
        let mut name_to_code = HashMap::with_capacity(OFFICIAL_ENTRIES.len() + LEGACY_ALIASES.len());
        for entry in OFFICIAL_ENTRIES {
            by_code.insert(entry.code, entry);
            name_to_code.insert(entry.enum_name.to_ascii_lowercase(), entry.code);
        }
        for (alias, target) in LEGACY_ALIASES {
            name_to_code.insert((*alias).to_ascii_lowercase(), *target);
        }
        Tables { by_code, name_to_code }
    })
}

struct Patterns {
    code_pat: Option<Regex>,
    qualified_generic_pat: Option<Regex>,
    enum_name_pat: Option<Regex>,
    http_context_pat: Option<Regex>,
    benign_error_code_pat: Option<Regex>,
}

fn patterns() -> &'static Patterns {
    static PATS: OnceLock<Patterns> = OnceLock::new();
    PATS.get_or_init(|| Patterns {
        code_pat: Regex::new(
            r"(?i)(?:error[\s_]*code|connection[\s_]*error|disconnect(?:ed|ion)?[\s_]*(?:reason|code)|(?:connect|disconnect|placelaunch|teleport|transport)[\s_]*errors|reason)\D{0,6}(\d{1,4})\b",
        )
        .ok(),
        qualified_generic_pat: Regex::new(r"(?i)\bconnectionerror[.:\s]+(ok|unknown)\b").ok(),
        enum_name_pat: Regex::new(concat!(
            r"(?i)\b(",
            r"ConnectErrors|AlreadyConnected|NoFreeIncomingConnections|ConnectionBanned|",
            r"InvalidPassword|IncompatibleProtocolVersion|IPRecentlyConnected|",
            r"OurSystemRequiresSecurity|SecurityKeyMismatch|",
            r"Disconnect[A-Za-z0-9]+|DisconnectionNotification|",
            r"Placelaunch[A-Za-z0-9]+|PlacelauchError|",
            r"Teleport[A-Za-z0-9]+|",
            r"ServerShutdown|ServerOutOfMemory|ServerEmpty|",
            r"ReplicatorTimeout|PlayerRemoved|",
            r"Network(?:Internal|Send|Timeout|Misbehavior|Security)|",
            r"ReplacementReady|PhantomFreeze|",
            r"Android(?:Anticheat|Emulator|Rooted)Kick|ScreentimeLockoutKick|",
            r"TransportErrors",
            r")\b"
        ))
        .ok(),
        http_context_pat: Regex::new(r"(?i)\bhttp\b").ok(),
        benign_error_code_pat: Regex::new(
            r#"(?i)(?:no\s+error[\s_]*code|error[\s_]*code["']?\s*[:=]\s*(?:""|''|["']?(?:null|none|ok|empty|false|n/?a|undefined|0)["']?(?:\s*[,}\]]|$)|-\d+\b))"#,
        )
        .ok(),
    })
}

pub fn official_count() -> usize {
    tables().by_code.len()
}

pub fn by_code(code: i32) -> Classification {
    if code == 0 {
        return Classification::from_static(&OK_IGNORE);
    }
    if let Some(entry) = tables().by_code.get(&code) {
        return Classification::from_static(entry);
    }
    if (1..=15).contains(&code) {
        return Classification {
            code,
            enum_name: format!("ConnectError_{code}"),
            kind: ErrorKind::LoadError,
            action: ErrorAction::RetryBackoff,
            base_delay_ms: 20_000,
            max_retries: 3,
            label_vi: format!("Lỗi kết nối (mã {code})"),
        };
    }
    if (256..=325).contains(&code) {
        return Classification {
            code,
            enum_name: format!("Disconnect_{code}"),
            kind: ErrorKind::SessionError,
            action: ErrorAction::RetryBackoff,
            base_delay_ms: 20_000,
            max_retries: 3,
            label_vi: format!("Ngắt kết nối (mã {code})"),
        };
    }
    if (512..=620).contains(&code) {
        return Classification {
            code,
            enum_name: format!("Placelaunch_{code}"),
            kind: ErrorKind::LoadError,
            action: ErrorAction::RetryBackoff,
            base_delay_ms: 25_000,
            max_retries: 3,
            label_vi: format!("Lỗi vào game (mã {code})"),
        };
    }
    if (768..=780).contains(&code) {
        return Classification {
            code,
            enum_name: format!("Teleport_{code}"),
            kind: ErrorKind::LoadError,
            action: ErrorAction::RetryBackoff,
            base_delay_ms: 25_000,
            max_retries: 3,
            label_vi: format!("Lỗi teleport (mã {code})"),
        };
    }
    if (1024..=1040).contains(&code) {
        return Classification {
            code,
            enum_name: format!("Transport_{code}"),
            kind: ErrorKind::Network,
            action: ErrorAction::RetryShort,
            base_delay_ms: 12_000,
            max_retries: 5,
            label_vi: format!("Lỗi mạng (mã {code})"),
        };
    }
    Classification::from_static(&NETWORK_GENERIC)
}

pub fn by_name(enum_name: &str) -> Option<Classification> {
    if enum_name.is_empty() {
        return None;
    }
    tables()
        .name_to_code
        .get(&enum_name.to_ascii_lowercase())
        .copied()
        .map(by_code)
}

pub fn is_raw_join_progress_line(line: &str) -> bool {
    line.contains("Joining game")
        || line.contains("game_join_loadtime")
        || line.contains("Replicator created")
}

pub fn is_join_progress_line(line: &str) -> bool {
    if !is_raw_join_progress_line(line) {
        return false;
    }
    classify_log_line(line).action == ErrorAction::Ignore
}

pub fn is_joined_line(line: &str) -> bool {
    line.contains("game_join_loadtime") || line.contains("Replicator created")
}

const fn is_umbrella_code(code: i32) -> bool {
    matches!(code, 0 | 1 | 2 | 256 | 512 | 768 | 1024)
}

/// Classifies a single Roblox log/logcat line following exact precedence rules:
/// 1. Unambiguous enum names (case-insensitive) + legacy/removed aliases.
/// 2. Qualified `ConnectionError.(OK|Unknown)`.
/// 3. Numeric error codes via `CODE_PATTERN`, skipping non-529 HTTP codes.
///    Specific numeric codes override umbrella enum codes (`0, 1, 2, 256, 512, 768, 1024`),
///    and numeric code > 1 overrides OK/Unknown (<= 1).
/// 4. Join progress lines (ignored only if no actionable error matched above).
/// 5. English dialog phrase fallbacks.
pub fn classify_log_line(line: &str) -> Classification {
    if line.is_empty() {
        return Classification::from_static(&OK_IGNORE);
    }
    let lower = line.to_ascii_lowercase();
    let tbl = tables();
    let pats = patterns();

    // 1. Exact enum names & aliases
    let mut by_enum: Option<Classification> = None;
    if let Some(ref re) = pats.enum_name_pat {
        for caps in re.captures_iter(line) {
            if let Some(m) = caps.get(1) {
                if let Some(&code) = tbl.name_to_code.get(&m.as_str().to_ascii_lowercase()) {
                    let candidate = by_code(code);
                    if !is_umbrella_code(candidate.code) {
                        return candidate;
                    }
                    if by_enum.is_none() {
                        by_enum = Some(candidate);
                    }
                }
            }
        }
    }

    // 2. Qualified ConnectionError.OK / ConnectionError.Unknown
    if by_enum.is_none() {
        if let Some(ref re) = pats.qualified_generic_pat {
            if let Some(caps) = re.captures(line) {
                if let Some(m) = caps.get(1) {
                    if let Some(&code) = tbl.name_to_code.get(&m.as_str().to_ascii_lowercase()) {
                        by_enum = Some(by_code(code));
                    }
                }
            }
        }
    }

    // 3. Numeric code matching
    let mut ignored_code = false;
    let has_http = pats
        .http_context_pat
        .as_ref()
        .is_some_and(|re| re.is_match(line));

    if let Some(ref re) = pats.code_pat {
        for caps in re.captures_iter(line) {
            let Some(m) = caps.get(1) else { continue };
            // Do not misparse negative values (e.g. "error_code": -1) as positive ConnectionError codes.
            if m.start() > 0 && line.as_bytes().get(m.start() - 1) == Some(&b'-') {
                ignored_code = true;
                continue;
            }
            let Ok(code) = m.as_str().parse::<i32>() else {
                continue;
            };
            // Explicit zero means OK/no error; keep scanning in case a real error code appears later on the same line.
            if code == 0 {
                ignored_code = true;
                continue;
            }
            if code == 200
                && !lower.contains("disconnect")
                && !lower.contains("connectionerror")
            {
                ignored_code = true;
                continue;
            }
            if has_http
                && code != 529
                && !lower.contains("disconnect")
                && !lower.contains("placelaunch")
                && !lower.contains("connectionerror")
            {
                ignored_code = true;
                continue;
            }
            let by_num = by_code(code);
            let overrides = match &by_enum {
                None => true,
                Some(existing) => {
                    !is_umbrella_code(by_num.code) || (existing.code <= 1 && by_num.code > 1)
                }
            };
            if overrides {
                return by_num;
            }
        }
    }

    if let Some(e) = by_enum {
        return e;
    }

    // 4. Pure join-progress lines (only after checking errors above)
    if is_raw_join_progress_line(line) {
        return Classification::from_static(&OK_IGNORE);
    }

    // 5. English dialog phrase fallbacks
    if lower.contains("server shutdown") || lower.contains("game ended") {
        return by_code(288);
    }
    let is_duplicate_account = lower.contains("same account launched")
        || lower.contains("launched from a different device")
        || lower.contains("logged in from another device")
        || lower.contains("logged in on another device")
        || lower.contains("already logged in on another")
        || (lower.contains("same account") && lower.contains("different device"));
    if is_duplicate_account {
        return by_code(264);
    }
    if lower.contains("game is full") || lower.contains("server is full") {
        return by_code(518);
    }
    if lower.contains("lost connection")
        || lower.contains("connection lost")
        || lower.contains("please reconnect")
        || lower.contains("disconnection notification")
        || lower.contains("disconnect with reason")
    {
        return Classification::from_static(&NETWORK_GENERIC);
    }
    let is_non_connection_warning = lower.contains("[flog::creatorwarning]")
        || lower.contains("[flog::luau")
        || lower.contains("[flog::audio")
        || lower.contains("audiostreamrecord")
        || lower.contains("audiostreamtrack");
    let is_benign_error_code = pats
        .benign_error_code_pat
        .as_ref()
        .is_some_and(|re| re.is_match(line));
    if !ignored_code
        && !is_benign_error_code
        && !is_non_connection_warning
        && (lower.contains("error code") || lower.contains("error_code"))
    {
        return Classification::from_static(&UNKNOWN_ERROR_CODE);
    }
    Classification::from_static(&OK_IGNORE)
}

/// Exponential backoff per consecutive failure, capped at 5 minutes (10 minutes for maintenance).
pub fn compute_backoff_ms(c: &Classification, consecutive_fails: u32) -> u64 {
    if matches!(c.action, ErrorAction::Ignore | ErrorAction::PauseWarn) {
        return 0;
    }
    let exp = consecutive_fails.saturating_sub(1).min(4);
    let delay = c.base_delay_ms.saturating_mul(1u64 << exp);
    let cap = if c.code == 274 || c.code == 275 {
        600_000
    } else {
        300_000
    };
    delay.clamp(5_000, cap)
}

/// Portable case-insensitive grep regex for Android Toybox (`grep -iE`).
pub const LOG_GREP_REGEX: &str = concat!(
    "Lost connection|Connection lost|DisconnectionNotification|Disconnection Notification|",
    "disconnect[a-z0-9_]*|error[ _]*code|connection[ _]*error|reason[^0-9]{0,6}[0-9]+|",
    "please reconnect|server ?shutdown|game ended|game is full|server is full|",
    "same account launched|launched from a? ?different device|logged in (from|on) another device|",
    "already logged in on another|Joining game|game_join_loadtime|Replicator created|",
    "ConnectErrors|AlreadyConnected|NoFreeIncomingConnections|ConnectionBanned|",
    "InvalidPassword|IncompatibleProtocolVersion|IPRecentlyConnected|",
    "OurSystemRequiresSecurity|SecurityKeyMismatch|Placelaunch[A-Za-z0-9]+|",
    "PlacelauchError|Teleport[A-Za-z0-9]+|ServerOutOfMemory|ServerEmpty|",
    "ReplicatorTimeout|PlayerRemoved|Network(Internal|Send|Timeout|Misbehavior|Security)|",
    "ReplacementReady|PhantomFreeze|Android(Anticheat|Emulator|Rooted)Kick|",
    "ScreentimeLockoutKick|TransportErrors"
);
