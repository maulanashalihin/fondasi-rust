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
impl From<&Flash> for FlashMsg {
    fn from(f: &Flash) -> Self {
        Self { kind: f.kind.clone(), msg: f.msg.clone() }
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
        flash: ctx.flash.as_ref().map(FlashMsg::from),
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
