#[allow(dead_code)] // email is read in the todos/notes phase
pub struct UserRow {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub password_hash: String,
    pub verified: bool,
    pub role: String,
}
