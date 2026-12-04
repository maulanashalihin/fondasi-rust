use sailfish::TemplateSimple;

use crate::middleware::flash::Flash;

/// Page context; mirrors fondasi Layout(title, desc, user, csrf, flash).
pub struct Ctx {
    pub title: &'static str,
    pub desc: &'static str,
    pub user: Option<DisplayUser>,
    pub csrf: String,
    pub flash: Option<Flash>,
}

/// Display identity for the shell: full name (or email fallback) plus a
/// one-letter avatar initial derived from it.
#[derive(Clone)]
pub struct DisplayUser {
    pub full: String,
    pub initial: String,
    pub email: String,
    pub is_admin: bool,
}

impl DisplayUser {
    pub fn new(full: String, email: String, is_admin: bool) -> Self {
        let initial = full
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "?".to_string());
        Self { full, initial, email, is_admin }
    }
}

#[derive(TemplateSimple)]
#[template(path = "layout.stpl")]
struct Layout {
    title: &'static str,
    desc: &'static str,
    user: Option<DisplayUser>,
    csrf: String,
    flash: Option<FlashMsg>,
    body: String,
}

#[derive(Clone)]
pub struct FlashMsg {
    pub kind: String,
    pub msg: String,
}

// askama needs pub fields; Flash middleware -> FlashMsg template.
impl From<Flash> for FlashMsg {
    fn from(f: Flash) -> Self {
        Self { kind: f.kind, msg: f.msg }
    }
}

pub fn s<T: TemplateSimple>(t: T) -> String {
    t.render_once().unwrap()
}

pub fn page(ctx: &Ctx, body: String) -> String {    Layout {
        title: ctx.title,
        desc: ctx.desc,
        user: ctx.user.clone(),
        csrf: ctx.csrf.clone(),
        flash: ctx.flash.clone().map(FlashMsg::from),
        body,
    }
    .render_once()
    .unwrap()
}

#[derive(TemplateSimple)]
#[template(path = "home.stpl")]
pub struct HomeT {
    pub user: Option<DisplayUser>,
}

#[derive(TemplateSimple)]
#[template(path = "register.stpl")]
pub struct RegisterT {
    pub csrf: String,
    pub email: String,
    pub email_err: String,
    pub password_err: String,
    pub top: String,
    pub google_enabled: bool,
}

#[derive(TemplateSimple)]
#[template(path = "admin.stpl")]
pub struct AdminT {
    pub users: Vec<AdminUser>,
    pub total_users: i64,
    pub queue_depth: i64,
}

#[derive(TemplateSimple)]
#[template(path = "login.stpl")]
pub struct LoginT {
    pub csrf: String,
    pub email: String,
    pub email_err: String,
    pub password_err: String,
    pub top: String,
    pub google_enabled: bool,
}

#[derive(TemplateSimple)]
#[template(path = "forgot.stpl")]
pub struct ForgotT {
    pub sent: bool,
    pub csrf: String,
    pub email: String,
    pub email_err: String,
}

#[derive(TemplateSimple)]
#[template(path = "reset.stpl")]
pub struct ResetT {
    pub csrf: String,
    pub token: String,
    pub password_err: String,
    pub top: String,
}

#[derive(TemplateSimple)]
#[template(path = "verify.stpl")]
pub struct VerifyT {
    pub err: String,
    pub csrf: String,
}

#[derive(TemplateSimple)]
#[template(path = "error_fragment.stpl")]
pub struct ErrorFragmentT {
    pub msg: String,
}

#[derive(TemplateSimple)]
#[template(path = "error.stpl")]
pub struct ErrorT {
    pub code: u16,
    pub title: String,
}

#[derive(TemplateSimple)]
#[template(path = "todos.stpl")]
pub struct TodosT {
    pub csrf: String,
    pub list: String,
    pub is_empty: bool,
    pub page: i64,
    pub total_pages: i64,
}

#[derive(TemplateSimple)]
#[template(path = "todos_list.stpl")]
pub struct TodoListT {
    pub csrf: String,
    pub items: Vec<TodoItem>,
}

#[derive(Clone, serde::Serialize)]
pub struct TodoItem {
    pub id: i64,
    pub title: String,
    pub done: bool,
}

#[derive(TemplateSimple)]
#[template(path = "notes.stpl")]
pub struct NotesT {
    pub csrf: String,
    pub q: String,
    pub list: String,
    pub page: i64,
    pub total_pages: i64,
    pub base: String,
}

#[derive(TemplateSimple)]
#[template(path = "notes_list.stpl")]
pub struct NoteListT {
    pub csrf: String,
    pub items: Vec<NoteItem>,
    pub q: String,
    pub is_empty: bool,
}

#[derive(TemplateSimple)]
#[template(path = "notes_edit.stpl")]
pub struct NoteEditT {
    pub csrf: String,
    pub id: i64,
    pub title: String,
    pub body: String,
}

#[derive(Clone, serde::Serialize)]
pub struct NoteItem {
    pub id: i64,
    pub title: String,
    pub body: String,
}

#[derive(Clone)]
pub struct AdminUser {
    pub email: String,
    pub role: String,
    pub verified: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::middleware::flash::Flash;

    fn ctx() -> Ctx {
        Ctx {
            title: "t",
            desc: "d",
            user: Some(DisplayUser::new("Ada Lovelace".into(), "a@b.c".into(), false)),
            csrf: "tok123".into(),
            flash: Some(Flash { kind: "success".into(), msg: "done!".into() }),
        }
    }

    #[test]
    fn display_user_fallback_initial() {
        let u = DisplayUser::new("!!!".into(), "a@b.c".into(), false);
        assert_eq!(u.initial, "?");
        assert_eq!(u.full, "!!!");
        let u = DisplayUser::new("Ada".into(), "a@b.c".into(), true);
        assert_eq!(u.initial, "A");
        assert!(u.is_admin);
    }

    #[test]
    fn flash_msg_converts_from_flash() {
        let msg = FlashMsg::from(Flash { kind: "error".into(), msg: "bad".into() });
        assert_eq!(msg.kind, "error");
        assert_eq!(msg.msg, "bad");
    }

    #[test]
    fn page_renders_user_flash_and_body() {
        let html = page(&ctx(), "<p>hello</p>".into());
        assert!(html.contains("<p>hello</p>"), "{html}");
        assert!(html.contains("content=\"tok123\""), "{html}");
        assert!(html.contains("a@b.c"), "{html}");
        assert!(html.contains("done!"), "{html}");
    }

    #[test]
    fn page_renders_without_user_or_flash() {
        let mut c = ctx();
        c.user = None;
        c.flash = None;
        let html = page(&c, "empty".into());
        assert!(html.contains("empty"), "{html}");
        assert!(html.contains("/login"), "{html}");
    }
}

