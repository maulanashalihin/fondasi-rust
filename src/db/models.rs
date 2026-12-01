#[allow(dead_code)] // email dibaca fase todos/notes
pub struct UserRow {
    pub id: i64,
    pub email: String,
    pub password_hash: String,
    pub verified: bool,
}
