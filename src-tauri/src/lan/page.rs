//! The page a phone loads: one pairing box, one textarea, nothing else.
//!
//! Deliberately a single self-contained document with inline CSS and script:
//! the phone may sit on a network with no internet access, and every external
//! resource would be both a failure mode and a privacy leak. There is no
//! framework and no build step — this string *is* the frontend.

/// Served at `GET /`.
pub const MOBILE_PAGE: &str = r#"<!doctype html>
<html lang="zh">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="color-scheme" content="light dark">
<meta name="robots" content="noindex,nofollow">
<title>拾笺 · 手机捕获 / Shijian Mobile Capture</title>
<style>
:root{
  --bg:#faf9f5;--fg:#1d1c1a;--muted:#6b6862;--line:#dcd8cf;--field:#ffffff;
  --accent:#3a5a40;--on-accent:#ffffff;--warn:#8a5a12;--ok:#2f6b3f;--bad:#a23b3b;
}
@media (prefers-color-scheme:dark){
  :root{--bg:#17181a;--fg:#ececea;--muted:#9a978f;--line:#313234;--field:#1f2124;
        --accent:#7fb08a;--on-accent:#12140f;--warn:#d8a75a;--ok:#8cc79c;--bad:#e08d8d;}
}
*{box-sizing:border-box}
[hidden]{display:none !important}
html{-webkit-text-size-adjust:100%}
body{
  margin:0 auto;padding:22px 18px 40px;max-width:560px;background:var(--bg);color:var(--fg);
  font:16px/1.55 -apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Hiragino Sans GB","Microsoft YaHei",sans-serif;
}
header{display:flex;align-items:baseline;gap:10px;margin-bottom:4px}
h1{font-size:19px;font-weight:650;margin:0}
header span{color:var(--muted);font-size:13px}
p.lead{color:var(--muted);font-size:14px;margin:0 0 20px}
label{display:block;font-size:13px;color:var(--muted);margin:0 0 6px}
input,textarea{
  width:100%;background:var(--field);color:var(--fg);border:1px solid var(--line);
  border-radius:10px;padding:12px 14px;font:inherit;
}
input{font-size:22px;letter-spacing:.24em;font-variant-numeric:tabular-nums}
textarea{min-height:42vh;resize:vertical;line-height:1.5}
input:focus,textarea:focus{outline:2px solid var(--accent);outline-offset:1px}
button{
  width:100%;margin-top:12px;padding:13px 16px;border:0;border-radius:10px;
  background:var(--accent);color:var(--on-accent);font:inherit;font-weight:600;
}
button[disabled]{opacity:.55}
button.ghost{
  background:transparent;color:var(--muted);font-weight:400;font-size:13px;
  margin-top:18px;padding:8px;text-decoration:underline;
}
#status{min-height:1.5em;margin:14px 0 0;font-size:14px;color:var(--muted)}
#status.ok{color:var(--ok)}
#status.bad{color:var(--bad)}
footer{margin-top:26px;padding-top:14px;border-top:1px solid var(--line);color:var(--muted);font-size:12.5px}
footer b{color:var(--warn);font-weight:600}
</style>
</head>
<body>
<header><h1>拾笺</h1><span>Shijian · 手机捕获 / Mobile capture</span></header>
<p class="lead">在同一个局域网内，把文字发到桌面便签 / Send plain text to your desktop notes over this network.</p>

<section id="pair">
  <label for="code">配对码 / Pairing code</label>
<input id="code" inputmode="text" autocapitalize="characters" autocorrect="off" spellcheck="false" autocomplete="one-time-code" maxlength="20" placeholder="ABCD-EFGH-JKMN">
  <button id="pair-btn" type="button">配对 / Pair</button>
</section>

<section id="compose" hidden>
  <label for="text">便签内容 / Note</label>
  <textarea id="text" placeholder="写点什么… / Write something…"></textarea>
  <button id="send-btn" type="button">发送 / Send</button>
  <button id="repair-btn" class="ghost" type="button">清除本机令牌并重新配对 / Forget this device and pair again</button>
</section>

<p id="status" role="status" aria-live="polite"></p>

<footer>
  <b>仅限可信网络 / Trusted networks only</b>：这是内网明文 HTTP（没有 HTTPS），
  同一网段的其他设备可以抓包看到内容。不要发送密钥、密码或加密内容。<br>
  This is plain HTTP on your local network — other devices on the same subnet can
  read the traffic. Do not send secrets, passwords or anything you encrypted.
</footer>

<script>
(function () {
  var KEY = "shijian.lan.token";
  var pairBox = document.getElementById("pair");
  var composeBox = document.getElementById("compose");
  var codeInput = document.getElementById("code");
  var textInput = document.getElementById("text");
  var statusLine = document.getElementById("status");
  var pairBtn = document.getElementById("pair-btn");
  var sendBtn = document.getElementById("send-btn");
  var repairBtn = document.getElementById("repair-btn");

  function token() {
    try { return window.localStorage.getItem(KEY); } catch (err) { return null; }
  }
  function remember(value) {
    try {
      if (value) { window.localStorage.setItem(KEY, value); }
      else { window.localStorage.removeItem(KEY); }
    } catch (err) { /* private mode: the token just does not survive a reload */ }
  }
  function say(message, kind) {
    statusLine.textContent = message;
    statusLine.className = kind || "";
  }
  function screen(name) {
    pairBox.hidden = name !== "pair";
    composeBox.hidden = name !== "compose";
  }
  function post(path, payload, withToken) {
    var headers = { "Content-Type": "application/json" };
    var value = token();
    if (withToken && value) { headers.Authorization = "Bearer " + value; }
    return fetch(path, {
      method: "POST",
      headers: headers,
      body: JSON.stringify(payload),
      cache: "no-store",
      credentials: "omit"
    }).then(function (response) {
      return response.json().catch(function () { return {}; }).then(function (data) {
        return { status: response.status, data: data };
      });
    });
  }

  pairBtn.addEventListener("click", function () {
var code = (codeInput.value || "").toUpperCase().replace(/[^A-Z0-9]/g, "");
if (code.length !== 12) { say("请输入 12 位配对码 / Enter the 12-character code", "bad"); return; }
    pairBtn.disabled = true;
    say("配对中… / Pairing…");
    post("/api/pair", { code: code }, false).then(function (result) {
      pairBtn.disabled = false;
      if (result.status === 200 && result.data.token) {
        remember(result.data.token);
        codeInput.value = "";
        screen("compose");
        say("已配对，可以发送了 / Paired. You can send now.", "ok");
        textInput.focus();
      } else {
        say(reason(result), "bad");
      }
    }).catch(function () { pairBtn.disabled = false; say("连不上桌面端 / Cannot reach the desktop app", "bad"); });
  });

  sendBtn.addEventListener("click", function () {
    var text = textInput.value || "";
    if (!text.trim()) { say("正文为空 / Nothing to send", "bad"); textInput.focus(); return; }
    sendBtn.disabled = true;
    say("发送中… / Sending…");
    post("/api/notes", { text: text }, true).then(function (result) {
      sendBtn.disabled = false;
      if (result.status === 200 && result.data.ok) {
        textInput.value = "";
        say(result.data.duplicate
          ? "这条已经存在，没有重复创建 / Already captured — no duplicate created"
          : "已保存到便签 / Saved", "ok");
        textInput.focus();
      } else if (result.status === 401) {
        remember(null);
        screen("pair");
        say("令牌已失效，请重新配对 / Session expired — pair again", "bad");
      } else {
        say(reason(result), "bad");
      }
    }).catch(function () { sendBtn.disabled = false; say("连不上桌面端 / Cannot reach the desktop app", "bad"); });
  });

  repairBtn.addEventListener("click", function () {
    remember(null);
    screen("pair");
    say("请在桌面端生成新的配对码 / Generate a new code on the desktop", "");
    codeInput.focus();
  });

  function reason(result) {
    if (result.data && result.data.reason) { return result.data.reason; }
    if (result.status === 429) { return "太频繁了，请稍后再试 / Too many requests, wait a moment"; }
    if (result.status === 413) { return "内容太长 / Too long"; }
    return "发送失败 / Request failed (" + result.status + ")";
  }

  screen(token() ? "compose" : "pair");
  if (token()) { textInput.focus(); } else { codeInput.focus(); }
})();
</script>
</body>
</html>
"#;
