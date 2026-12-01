use askama::Template;

use crate::middleware::flash::Flash;

/// Konteks halaman; mirror fondasi Layout(title, desc, user, csrf, flash).
pub struct Ctx {
    pub title: &'static str,
    pub desc: &'static str,
    pub user: Option<String>,
    pub csrf: String,
    pub flash: Option<Flash>,
}

#[derive(Template)]
#[template(path = "layout.html")]
struct Layout {
    title: &'static str,
    desc: &'static str,
    user: Option<String>,
    csrf: String,
    flash: Option<FlashMsg>,
    body: String,
}

#[derive(Clone)]
pub struct FlashMsg {
    pub kind: String,
    pub msg: String,
}

// askama butuh field pub; Flash middleware -> FlashMsg template.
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

frag!(HomeT, "home.html" { user: Option<String>, csrf: String });
frag!(RegisterT, "register.html" { err: String, csrf: String });
frag!(LoginT, "login.html" { err: String, csrf: String });
frag!(ForgotT, "forgot.html" { sent: bool, csrf: String });
frag!(ResetT, "reset.html" { err: String, token: String, csrf: String });
frag!(VerifyT, "verify.html" { err: String, csrf: String });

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

#[derive(Clone)]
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
    pub is_empty: bool,
    pub page: i64,
    pub total_pages: i64,
    pub base: String,
}

#[derive(Template)]
#[template(path = "notes_list.html")]
pub struct NoteListT {
    pub items: Vec<NoteItem>,
}

#[derive(Template)]
#[template(path = "notes_edit.html")]
pub struct NoteEditT {
    pub csrf: String,
    pub id: i64,
    pub title: String,
    pub body: String,
}

#[derive(Clone)]
pub struct NoteItem {
    pub id: i64,
    pub title: String,
    pub body: String,
}
