//! Connection passwords in the macOS Keychain (one generic password per connection).

use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};
use uuid::Uuid;

const SERVICE: &str = "Rimble DB Client";
/// `errSecItemNotFound`
const ITEM_NOT_FOUND: i32 = -25300;

pub fn save_password(connection_id: Uuid, password: &str) -> Result<(), String> {
    if password.is_empty() {
        return delete_password(connection_id);
    }
    set_generic_password(SERVICE, &connection_id.to_string(), password.as_bytes())
        .map_err(|e| format!("キーチェーンに保存できません: {e}"))
}

/// Returns an empty string when no password is stored.
pub fn load_password(connection_id: Uuid) -> Result<String, String> {
    match get_generic_password(SERVICE, &connection_id.to_string()) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| "キーチェーンのパスワードが不正です".to_owned()),
        Err(e) if e.code() == ITEM_NOT_FOUND => Ok(String::new()),
        Err(e) => Err(format!("キーチェーンから読み込めません: {e}")),
    }
}

pub fn delete_password(connection_id: Uuid) -> Result<(), String> {
    match delete_generic_password(SERVICE, &connection_id.to_string()) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == ITEM_NOT_FOUND => Ok(()),
        Err(e) => Err(format!("キーチェーンから削除できません: {e}")),
    }
}
