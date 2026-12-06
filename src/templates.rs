use askama::Template;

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

#[derive(Template)]
#[template(path = "layout.html")]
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

pub fn s<T: Template>(t: T) -> String {
    t.render().unwrap()
}

pub fn page(ctx: &Ctx, body: String) -> String {    Layout {
        title: ctx.title,
        desc: ctx.desc,
        user: ctx.user.clone(),
        csrf: ctx.csrf.clone(),
        flash: ctx.flash.clone().map(FlashMsg::from),
        body,
    }
    .render()
    .unwrap()
}

macro_rules! frag {
    ($name:ident, $path:literal { $($f:ident : $t:ty),* }) => {
        #[derive(Template)]
        #[template(path = $path)]
        pub struct $name {
            $(pub $f : $t,)*
        }
    };
}

frag!(HomeT, "home.html" { user: Option<DisplayUser> });
frag!(RegisterT, "register.html" { csrf: String, email: String, email_err: String, password_err: String, top: String, google_enabled: bool });
frag!(AdminT, "admin.html" { users: Vec<AdminUser>, total_users: i64, queue_depth: i64 });
frag!(LoginT, "login.html" { csrf: String, email: String, email_err: String, password_err: String, top: String, google_enabled: bool });
frag!(ForgotT, "forgot.html" { sent: bool, csrf: String, email: String, email_err: String });
frag!(ResetT, "reset.html" { csrf: String, token: String, password_err: String, top: String });
frag!(VerifyT, "verify.html" { err: String, csrf: String });
frag!(ErrorFragmentT, "error_fragment.html" { msg: String });

#[derive(Template)]
#[template(path = "error.html")]
pub struct ErrorT {
    pub code: u16,
    pub title: String,
}

#[derive(Template)]
#[template(path = "todos.html")]
pub struct TodosT {
    pub csrf: String,
    pub list: String,
    pub is_empty: bool,
    pub page: i64,
    pub total_pages: i64,
}

#[derive(Template)]
#[template(path = "todos_list.html")]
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

#[derive(Template)]
#[template(path = "notes.html")]
pub struct NotesT {
    pub csrf: String,
    pub q: String,
    pub list: String,
    pub page: i64,
    pub total_pages: i64,
    pub base: String,
}

#[derive(Template)]
#[template(path = "notes_list.html")]
pub struct NoteListT {
    pub csrf: String,
    pub items: Vec<NoteItem>,
    pub q: String,
    pub is_empty: bool,
}

#[derive(Template)]
#[template(path = "notes_edit.html")]
pub struct NoteEditT {
    pub csrf: String,
    pub id: i64,
    pub title: String,
    pub body: String,
}

#[derive(Template)]
#[template(path = "notes_new.html")]
pub struct NoteNewT {
    pub csrf: String,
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
