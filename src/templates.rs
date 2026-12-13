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
    toast_init: String,
    main_class: &'static str,
    shell_class: &'static str,
    show_footer: bool,
    is_auth: bool,
    body: String,
}

/// Auth pages (login/register/forgot/reset/verify) use their own shell:
/// no marketing header, vertically centered card (Dulak AuthLayout pattern).
fn is_auth_title(title: &str) -> bool {
    matches!(
        title,
        "login" | "register" | "forgot password" | "reset password" | "verify email" | "resend verification"
    )
}

/// Landing pages (guest home) get the wide marketing container; app and
/// auth pages keep the narrow reading column.
fn main_class(ctx: &Ctx) -> &'static str {
    if ctx.user.is_none() && is_auth_title(ctx.title) {
        return "flex min-h-screen items-center justify-center p-6";
    }
    if ctx.title == "home" && ctx.user.is_none() {
        "mx-auto w-full max-w-6xl px-4 py-6 sm:px-6 sm:py-8"
    } else {
        "mx-auto max-w-3xl px-4 py-6 sm:px-6 sm:py-8"
    }
}

/// Shell root classes: authed pages keep the sidebar indent; guest pages
/// (incl. the footer-terminated landing page) stay plain block flow so the
/// document ends at the footer instead of stretching a void inside main.
fn shell_class(ctx: &Ctx) -> &'static str {
    if ctx.user.is_some() {
        "beui-sidebar-content"
    } else {
        ""
    }
}

fn js_string(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

/// Alpine pushToast(...) expression seeding the toast stack from a server
/// flash (Dulak mapping: success -> "Done", error -> "Something went
/// wrong", other kinds -> message as title). Empty when there is no flash.
fn flash_toast_call(f: Option<&Flash>) -> String {
    let Some(f) = f else { return String::new() };
    let (title, desc): (&str, &str) = match f.kind.as_str() {
        "success" => ("Done", f.msg.as_str()),
        "error" => ("Something went wrong", f.msg.as_str()),
        _ => (f.msg.as_str(), ""),
    };
    format!(
        "pushToast({{kind:{},title:{},description:{}}})",
        js_string(&f.kind),
        js_string(title),
        js_string(desc)
    )
}

#[derive(Clone)]
#[allow(dead_code)] // fields kept for the layout flash match; the toast seed uses toast_init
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
        toast_init: flash_toast_call(ctx.flash.as_ref()),
        main_class: main_class(ctx),
        shell_class: shell_class(ctx),
        show_footer: ctx.user.is_none() && ctx.title == "home",
        is_auth: is_auth_title(ctx.title),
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

frag!(HomeT, "home.html" { user: Option<DisplayUser>, todo_count: i64, note_count: i64 });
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

#[derive(Template)]
#[template(path = "profile.html")]
pub struct ProfileT {
    pub csrf: String,
    pub email: String,
    pub name: String,
    pub initial: String,
    pub role: String,
    pub verified: bool,
    pub has_password: bool,
    pub name_value: String,
    pub name_err: String,
    pub current_err: String,
    pub password_err: String,
    pub confirm_err: String,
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
        // guest bare chrome: brand + theme toggle, no topnav links/nav menu
        assert!(html.contains("theme-toggle"), "{html}");
        assert!(html.contains("fondasi"), "{html}");
    }

    #[test]
    fn flash_toast_call_maps_kinds() {
        let f = Flash { kind: "success".into(), msg: "yay".into() };
        assert_eq!(flash_toast_call(Some(&f)), r#"pushToast({kind:"success",title:"Done",description:"yay"})"#);
        let f = Flash { kind: "error".into(), msg: "bad \"thing\"".into() };
        assert!(flash_toast_call(Some(&f)).contains("Something went wrong"));
        let f = Flash { kind: "info".into(), msg: "hi".into() };
        assert_eq!(flash_toast_call(Some(&f)), r#"pushToast({kind:"info",title:"hi",description:""})"#);
        assert_eq!(flash_toast_call(None), "");
    }
}
