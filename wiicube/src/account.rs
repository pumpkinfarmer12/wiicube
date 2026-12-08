//! The player's Microsoft account: signing in with a code that is typed on another device, the way
//! from there to a Minecraft profile (Xbox Live, XSTS, Minecraft's services), joining servers that
//! check accounts, and the keys chat is signed with.
//!
//! What lets us in again is kept on the card, sealed for this console ([`key`]). No token is ever
//! logged, put in an error or shown.

use std::fs;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use horizon_protocol::rsa::{RsaPrivateKey, RsaPublicKey};
use horizon_protocol::secure_chat::ProfileKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::secure::{self, Answer};
use crate::skins::base64;
use crate::sys;

/// Who the game is to Microsoft, if it was built knowing that; `config.txt` can say so too. Not a
/// secret, but one's own: see `MICROSOFT SIGN-IN.txt`.
pub const APP: Option<&str> = option_env!("WIICUBE_MSA_CLIENT_ID");

const MICROSOFT: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0";
const XBOX: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const MINECRAFT: &str = "https://api.minecraftservices.com";
const SESSION: &str = "https://sessionserver.mojang.com/session/minecraft/join";
const SCOPE: &str = "XboxLive.signin offline_access";
const FILE: &str = "account.dat";
const NOT_OWNED: &str = "This account doesn't own Minecraft: Java Edition.";
const AGAIN: &str = "Your sign-in has run out. In Options, Account: sign out, then sign in again.";
const HOUR: i64 = 3_600_000;

#[derive(Clone)]
struct Account {
    name: String,
    uuid: u128,
    /// Microsoft's, for new ones.
    refresh: String,
    /// Minecraft's, and until when it is good (milliseconds since 1970).
    token: String,
    until: i64,
}

/// What is to be typed, and where.
#[derive(Clone)]
pub struct Code {
    pub code: String,
    pub link: String,
    pub until: Instant,
    /// The picture to scan: its side, and which squares are dark.
    pub picture: Arc<(usize, Vec<bool>)>,
}

/// How far signing in is.
#[derive(Clone, Default)]
pub enum Step {
    #[default]
    None,
    Asking,
    Code(Code),
    Checking(&'static str),
    Failed(String),
}

#[derive(Default)]
struct State {
    app: String,
    me: Option<Account>,
    step: Step,
    /// Counts the tries: one that was given up on ends by itself.
    attempt: u32,
    keys: Option<(u128, Arc<Keys>)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

struct Held(MutexGuard<'static, Option<State>>);

impl std::ops::Deref for Held {
    type Target = State;
    fn deref(&self) -> &State {
        self.0.as_ref().unwrap()
    }
}

impl std::ops::DerefMut for Held {
    fn deref_mut(&mut self) -> &mut State {
        self.0.as_mut().unwrap()
    }
}

fn state() -> Held {
    let mut s = STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    s.get_or_insert_default();
    Held(s)
}

/// Reads who signed in before.
pub fn start(app: &str) {
    let me = load();
    let mut s = state();
    s.app = if app.is_empty() { APP.unwrap_or_default().trim().into() } else { app.trim().into() };
    crate::say!("account: {}; app {}", if me.is_some() { "signed in" } else { "none" }, if s.app.is_empty() { "unknown" } else { "known" });
    s.me = me;
}

/// Whether the game knows who it is to Microsoft; nobody can sign in else. One that does lets only
/// those play who signed in, on any server: Mojang approves no app that doesn't.
pub fn possible() -> bool {
    !state().app.is_empty()
}

/// The account's name and id.
pub fn me() -> Option<(String, u128)> {
    state().me.as_ref().map(|m| (m.name.clone(), m.uuid))
}

/// Who plays: only an account that signed in and owns the game, on every server, also those that
/// don't check accounts. Mojang approves no app that lets anybody play without.
pub fn player() -> Result<(String, u128), String> {
    me().ok_or_else(|| match possible() {
        true => "Sign in first: Options, Account.".into(),
        false => "This WiiCube has no Microsoft app ID yet, so nobody can sign in or play: see MICROSOFT SIGN-IN.txt.".into(),
    })
}

/// At every start: asks Minecraft's services again whether the account still owns the game (and
/// renews its token when that is due). Without a network the last answer stands; a no signs out.
pub fn check() {
    if !possible() || me().is_none() {
        return;
    }
    let _ = sys::thread("account check").spawn(|| {
        sys::place(sys::Core::Workers, 20);
        let owns = fresh().and_then(|me| {
            let a = stubborn(|| get(&format!("{MINECRAFT}/entitlements/mcstore"), &me.token))?;
            if a.status != 200 {
                return Err(format!("Couldn't see which games this account owns ({}).", a.status));
            }
            if owned(&a.json()) { Ok(()) } else { Err(NOT_OWNED.into()) }
        });
        match owns {
            Ok(()) => crate::say!("account checked"),
            Err(e) if e == NOT_OWNED => {
                crate::say!("account check: {e}");
                sign_out();
                state().step = Step::Failed(e);
            }
            // Offline, most likely: as the last time.
            Err(e) => crate::say!("account check: {e}"),
        }
    });
}

/// Whether Minecraft's answer about the account's games has Java Edition in it (Game Pass too).
fn owned(v: &Value) -> bool {
    v["items"].as_array().is_some_and(|l| l.iter().any(|i| matches!(i["name"].as_str(), Some("game_minecraft" | "product_minecraft"))))
}

pub fn step() -> Step {
    state().step.clone()
}

/// The player leaves the page: whatever goes on ends.
pub fn cancel() {
    let mut s = state();
    s.attempt += 1;
    s.step = Step::None;
}

pub fn sign_out() {
    let mut s = state();
    s.attempt += 1;
    (s.me, s.keys, s.step) = (None, None, Step::None);
    let path = format!("{}/{FILE}", sys::FOLDER);
    // Not just forgotten: gone.
    if let Ok(len) = fs::metadata(&path).map(|m| m.len()) {
        let _ = fs::write(&path, vec![0; len as usize]);
        let _ = fs::remove_file(&path);
    }
}

pub fn sign_in() {
    let (app, attempt) = {
        let mut s = state();
        s.attempt += 1;
        s.step = Step::Asking;
        (s.app.clone(), s.attempt)
    };
    let _ = crate::sys::thread("sign in").spawn(move || {
        sys::place(sys::Core::Workers, 20);
        let tell = |step: Step| {
            let mut s = state();
            let wanted = s.attempt == attempt;
            if wanted {
                s.step = step;
            }
            wanted
        };
        match through(&app, &tell) {
            Ok(Some(me)) => {
                if state().attempt == attempt {
                    // The card is slow: not while anybody waits for the state.
                    save(&me);
                    let mut s = state();
                    (s.me, s.keys, s.step) = (Some(me), None, Step::None);
                }
            }
            Ok(None) => {}
            Err(e) => {
                crate::say!("signing in failed: {e}");
                tell(Step::Failed(e));
            }
        }
    });
}

/// The services' address, or a test's own.
fn at(url: &str) -> String {
    if crate::DEMO
        && let Ok(base) = fs::read_to_string(format!("{}/services.txt", sys::FOLDER))
    {
        return url.replacen("https:/", base.trim(), 1);
    }
    url.into()
}

fn text(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().map(str::to_owned)
}

fn form(url: &str, fields: &[(&str, &str)]) -> Result<Answer, String> {
    secure::ask("POST", &at(url), &[("Content-Type", "application/x-www-form-urlencoded")], &secure::form(fields))
}

fn post(url: &str, token: Option<&str>, body: &str) -> Result<Answer, String> {
    let bearer = token.map(|t| format!("Bearer {t}"));
    let mut headers = vec![("Content-Type", "application/json")];
    headers.extend(bearer.as_deref().map(|b| ("Authorization", b)));
    secure::ask("POST", &at(url), &headers, body)
}

fn get(url: &str, token: &str) -> Result<Answer, String> {
    secure::ask("GET", &at(url), &[("Authorization", &format!("Bearer {token}"))], "")
}

/// Asks again for a while when there is no way there: Wi-Fi comes and goes.
fn stubborn(ask: impl Fn() -> Result<Answer, String>) -> Result<Answer, String> {
    for wait in [1, 3] {
        match ask() {
            Err(_) => std::thread::sleep(Duration::from_secs(wait)),
            ok => return ok,
        }
    }
    ask()
}

/// What Microsoft says is wrong.
fn refused(v: &Value) -> String {
    match v["error"].as_str() {
        Some("authorization_declined") => "The sign-in was declined.".into(),
        Some("expired_token" | "bad_verification_code") => "The code has run out. Try again.".into(),
        Some("invalid_grant") => AGAIN.into(),
        Some("invalid_client" | "unauthorized_client" | "invalid_request") => "Microsoft doesn't know this app. Check microsoft_app in config.txt.".into(),
        Some("temporarily_unavailable") => "Microsoft can't answer right now. Try again later.".into(),
        Some(other) => format!("Microsoft refused the sign-in ({other})."),
        None => "Microsoft gave a strange answer. Try again later.".into(),
    }
}

/// The whole way, from a code to a profile. None if the player gave up.
fn through(app: &str, tell: &dyn Fn(Step) -> bool) -> Result<Option<Account>, String> {
    let a = stubborn(|| form(&format!("{MICROSOFT}/devicecode"), &[("client_id", app), ("scope", SCOPE)]))?.json();
    let (Some(code), Some(device)) = (text(&a, "user_code"), text(&a, "device_code")) else { return Err(refused(&a)) };
    let link = text(&a, "verification_uri").unwrap_or_else(|| "https://www.microsoft.com/link".into());
    // Only the page: Microsoft doesn't support the code in its address, so the code is typed. A
    // shorter address is also a coarser picture, easier to scan.
    let picture = qrcodegen::QrCode::encode_text(&link, qrcodegen::QrCodeEcc::Medium).map_err(|e| e.to_string())?;
    let side = picture.size() as usize;
    let squares = (0..side * side).map(|i| picture.get_module((i % side) as i32, (i / side) as i32)).collect();
    let until = Instant::now() + Duration::from_secs(a["expires_in"].as_u64().unwrap_or(900));
    let shown = Code { code, link: link.trim_start_matches("https://").trim_start_matches("www.").into(), until, picture: Arc::new((side, squares)) };
    if !tell(Step::Code(shown.clone())) {
        return Ok(None);
    }
    let mut every = a["interval"].as_u64().unwrap_or(5).clamp(1, 60);
    let (access, refresh) = loop {
        for _ in 0..every * 5 {
            std::thread::sleep(Duration::from_millis(200));
            if !tell(Step::Code(shown.clone())) {
                return Ok(None);
            }
        }
        if Instant::now() > until {
            return Err("The code has run out. Try again.".into());
        }
        // No way there just now: ask at the next turn.
        let Ok(a) = form(&format!("{MICROSOFT}/token"), &[("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("client_id", app), ("device_code", &device)]) else { continue };
        let a = a.json();
        match a["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => every += 5,
            _ => break tokens(&a)?,
        }
    };
    finish(access, refresh, &|what| tell(Step::Checking(what))).map(Some)
}

fn tokens(a: &Value) -> Result<(String, String), String> {
    Ok((text(a, "access_token").ok_or_else(|| refused(a))?, text(a, "refresh_token").ok_or_else(|| refused(a))?))
}

/// From Microsoft's token to the player's profile.
fn finish(access: String, refresh: String, tell: &dyn Fn(&'static str) -> bool) -> Result<Account, String> {
    tell("Signing in to Xbox Live...");
    let body = json!({
        "Properties": { "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={access}") },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT",
    });
    let a = stubborn(|| post(XBOX, None, &body.to_string()))?;
    let xbox = text(&a.json(), "Token").ok_or_else(|| format!("Xbox Live refused the sign-in ({}).", a.status))?;
    let body = json!({
        "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbox] },
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT",
    });
    let a = stubborn(|| post(XSTS, None, &body.to_string()))?;
    let v = a.json();
    if let Some(e) = v["XErr"].as_u64() {
        return Err(match e {
            2148916233 => "This account has no Xbox profile yet. Make one at xbox.com, then try again.".into(),
            2148916235 => "Xbox Live isn't available in your country.".into(),
            2148916236 | 2148916237 => "This account needs an adult check at xbox.com first.".into(),
            2148916238 => "This is a child's account: an adult has to add it to a family first.".into(),
            e => format!("Xbox Live refused the sign-in ({e})."),
        });
    }
    let (Some(xsts), Some(hash)) = (text(&v, "Token"), v.pointer("/DisplayClaims/xui/0/uhs").and_then(Value::as_str)) else {
        return Err(format!("Xbox Live refused the sign-in ({}).", a.status));
    };
    tell("Signing in to Minecraft...");
    let body = json!({ "identityToken": format!("XBL3.0 x={hash};{xsts}") });
    let a = stubborn(|| post(&format!("{MINECRAFT}/authentication/login_with_xbox"), None, &body.to_string()))?;
    let v = a.json();
    let token = match (a.status, text(&v, "access_token")) {
        (200, Some(t)) => t,
        (403, _) => return Err("Mojang hasn't approved this app yet. See MICROSOFT SIGN-IN.txt.".into()),
        (429, _) => return Err("Too many sign-ins in a short time. Wait a minute, then try again.".into()),
        (s, _) => return Err(format!("Minecraft's services refused the sign-in ({s}).")),
    };
    let until = secure::now() + v["expires_in"].as_i64().unwrap_or(86400) * 1000;
    tell("Looking for your profile...");
    let owned_games = stubborn(|| get(&format!("{MINECRAFT}/entitlements/mcstore"), &token))?;
    if owned_games.status != 200 {
        return Err(format!("Couldn't see which games this account owns ({}).", owned_games.status));
    }
    if !owned(&owned_games.json()) {
        return Err(NOT_OWNED.into());
    }
    let a = stubborn(|| get(&format!("{MINECRAFT}/minecraft/profile"), &token))?;
    if a.status == 404 {
        return Err("This account has no player name yet. Choose one at minecraft.net, then try again.".into());
    }
    let v = a.json();
    let uuid = text(&v, "id").and_then(|i| u128::from_str_radix(&i.replace('-', ""), 16).ok());
    let (Some(uuid), Some(name)) = (uuid, text(&v, "name")) else { return Err(format!("Couldn't read the player's profile ({}).", a.status)) };
    Ok(Account { name, uuid, refresh, token, until })
}

/// The account with a token that is good for a while yet.
fn fresh() -> Result<Account, String> {
    // One at a time: the next finds what the first got.
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock();
    let (me, app) = {
        let s = state();
        (s.me.clone().ok_or("This server checks Microsoft accounts, and nobody is signed in: see Options, Account.")?, s.app.clone())
    };
    if me.until > secure::now() + HOUR {
        return Ok(me);
    }
    let a = stubborn(|| form(&format!("{MICROSOFT}/token"), &[("grant_type", "refresh_token"), ("client_id", &app), ("refresh_token", &me.refresh), ("scope", SCOPE)]))?;
    let (access, refresh) = tokens(&a.json())?;
    let new = finish(access, refresh, &|_| true)?;
    save(&new);
    let mut s = state();
    // Signed out meanwhile, or somebody else.
    if s.me.as_ref().is_none_or(|m| m.uuid != new.uuid) {
        drop(s);
        sign_out();
        return Err(AGAIN.into());
    }
    s.me = Some(new.clone());
    Ok(new)
}

/// Tells Mojang that the account is about to join the server with this hash
/// (MinecraftServicesSessionService.joinServer).
pub fn join(server: &str) -> Result<(), String> {
    // A token can end before its time (the account signed out everywhere, say): then with a new one.
    match join_once(server) {
        Err(None) => join_once(server).map_err(|e| e.unwrap_or_else(|| AGAIN.into())),
        Err(Some(e)) => Err(e),
        Ok(()) => Ok(()),
    }
}

/// An error of no words is a token that isn't good any more.
fn join_once(server: &str) -> Result<(), Option<String>> {
    let me = fresh()?;
    let body = json!({ "accessToken": me.token, "selectedProfile": format!("{:032x}", me.uuid), "serverId": server });
    let a = stubborn(|| post(SESSION, None, &body.to_string())).map_err(|_| "The authentication servers are currently not reachable. Please try again.".to_string())?;
    if (200..300).contains(&a.status) {
        return Ok(());
    }
    let v = a.json();
    Err(Some(match (v["error"].as_str().unwrap_or(""), a.status) {
        ("InsufficientPrivilegesException", _) => "Multiplayer is disabled. Please check your Microsoft account settings.".into(),
        ("multiplayer.access.banned" | "FORCED_USERNAME_CHANGE", _) => "You are banned from playing online.".into(),
        ("ForbiddenOperationException", _) | (_, 401) => {
            if let Some(m) = &mut state().me {
                m.until = 0;
            }
            return Err(None);
        }
        (_, s) => format!("The authentication servers answered {s}. Please try again."),
    }))
}

/// What chat is signed with (ProfileKeyPair).
pub struct Keys {
    pub own: RsaPrivateKey,
    pub shown: ProfileKey,
    /// When to get others.
    pub until: i64,
}

/// The account's keys, and whose they are; none when nobody is signed in or there is no way to get them.
pub fn keys() -> Option<(u128, Arc<Keys>)> {
    if let Some(k) = state().keys.clone().filter(|k| k.1.until > secure::now()) {
        return Some(k);
    }
    let me = fresh().ok()?;
    let a = stubborn(|| post(&format!("{MINECRAFT}/player/certificates"), Some(&me.token), "")).ok()?;
    let Some(keys) = read_keys(&a.json()) else {
        crate::say!("no keys for chat ({})", a.status);
        return None;
    };
    let keys = (me.uuid, Arc::new(keys));
    state().keys = Some(keys.clone());
    Some(keys)
}

/// KeyPairResponse.
fn read_keys(v: &Value) -> Option<Keys> {
    let pem = |t: &str| base64(&t.lines().filter(|l| !l.starts_with("-----")).collect::<String>());
    let field = |path: &str| v.pointer(path).and_then(Value::as_str);
    let own = RsaPrivateKey::from_der(&pem(field("/keyPair/privateKey")?)?).ok()?;
    let key = pem(field("/keyPair/publicKey")?)?;
    if RsaPublicKey::from_der(&key).ok()? != own.public {
        return None;
    }
    let shown = ProfileKey { expires_at: secure::instant(field("/expiresAt")?)?, key, signature: base64(field("/publicKeySignatureV2")?)? };
    Some(Keys { own, shown, until: secure::instant(field("/refreshedAfter")?)? })
}

/// What the file is sealed with: made from the console's serial number, so that a card (or a copy of
/// the folder) that goes elsewhere takes nobody's account along. Somebody who wants in badly and has
/// the console's number gets in: it is a drawer's lock, not a safe's. None when the number can't be
/// read: a key made of nothing but this program would lock nothing, so then nothing is kept.
fn key() -> Option<[u8; 32]> {
    use cafe_sys::coreinit::{ios, mcp};
    let mut settings = std::mem::MaybeUninit::<Aligned>::zeroed();
    #[repr(C, align(64))]
    struct Aligned(mcp::SysProdSettings, [u8; 64]);
    let mut h = Sha256::new();
    h.update(b"horizon-wiiu account");
    let mut read = false;
    unsafe {
        let handle = mcp::open();
        if handle != ios::Handle(-1) {
            let s = settings.as_mut_ptr();
            if mcp::get_sys_prod_settings(handle, &raw mut (*s).0) == mcp::Error::SUCCESS {
                let s = &raw const (*s).0;
                h.update((&raw const (*s).code_id).cast::<[u8; 8]>().read());
                h.update((&raw const (*s).serial_id).cast::<[u8; 12]>().read());
                read = true;
            }
            mcp::close(handle);
        }
    }
    let mut k: [u8; 32] = h.finalize().into();
    for _ in 0..20_000 {
        k = Sha256::digest(k).into();
    }
    read.then_some(k)
}

fn save(me: &Account) {
    let plain = json!({ "name": me.name, "uuid": format!("{:032x}", me.uuid), "refresh": me.refresh, "token": me.token, "until": me.until }).to_string();
    let mut nonce = [0; 12];
    if horizon_protocol::crypto::random_bytes(&mut nonce).is_err() {
        return;
    }
    let Some(key) = key() else {
        crate::say!("couldn't read the console's serial number: the sign-in isn't kept");
        return;
    };
    let Ok(sealed) = ChaCha20Poly1305::new(&key.into()).encrypt(Nonce::from_slice(&nonce), plain.as_bytes()) else { return };
    let path = format!("{}/{FILE}", sys::FOLDER);
    let part = format!("{path}.part");
    let all = [&nonce[..], &sealed].concat();
    if let Err(e) = fs::write(&part, all).and_then(|()| {
        let _ = fs::remove_file(&path);
        fs::rename(&part, &path)
    }) {
        crate::say!("couldn't keep the sign-in: {e}");
    }
}

fn load() -> Option<Account> {
    let path = format!("{}/{FILE}", sys::FOLDER);
    // The console may have gone out between taking the old one away and putting the new one there.
    let all = fs::read(&path).or_else(|_| fs::read(format!("{path}.part"))).ok()?;
    let key = key()?;
    let plain = all.split_at_checked(12).and_then(|(n, sealed)| ChaCha20Poly1305::new(&key.into()).decrypt(Nonce::from_slice(n), sealed).ok());
    let Some(plain) = plain else {
        crate::say!("the kept sign-in isn't this console's");
        return None;
    };
    let v: Value = serde_json::from_slice(&plain).ok()?;
    Some(Account {
        name: text(&v, "name")?,
        uuid: u128::from_str_radix(v["uuid"].as_str()?, 16).ok()?,
        refresh: text(&v, "refresh")?,
        token: text(&v, "token")?,
        until: v["until"].as_i64()?,
    })
}
