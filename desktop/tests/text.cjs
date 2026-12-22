const assert = require("node:assert/strict");
const vm = require("node:vm");
const fs = require("node:fs");
const context = {};
// Exercise startup ordering, reconnect consent and the composer with isolated UI doubles.
const app = fs.readFileSync(require.resolve("../ui/app.js"),"utf8");
const abilities = fs.readFileSync(require.resolve("../ui/abilities.js"),"utf8");
async function startup() {
  const url = "https://fixture.invalid:5001";
  const reason = `Review ${url}`;
  const nodes = {"#app":{hidden:true},".status":{},"#model-notice button":{},"#message":{value:"follow-up"},".messages":{append:()=>{}}};
  const events = {}, calls = [];
  let consent = false;
  const ui = {
    state:{engine:{}, boot:{model:"tabbyapi:fixture"}},
    listen:(name,fn)=>{events[name]=fn;}, $:name=>nodes[name],
    h:()=>({}), userMsg:()=>({}), grow(){},saveDraft(){},
    showEngine(){},applyPolicy(){},refreshChats:async()=>[],newChat:async()=>{},
    invoke: async name=>{calls.push(name);return {urls:[url],saved:url,warning:"test"};},
    choices:async (_,msg,options)=>{assert.equal(msg,reason);assert.equal(options[0][1],"review");return "review";},
    confirmDialog:async()=>consent
  };
  const section=(start,end)=>app.slice(app.indexOf(start),app.indexOf(end,app.indexOf(start)));
  vm.runInNewContext([
    section('listen("setup_error"', "function showEngine()"),
    section("async function enterApp(", "function applyPolicy("),
    section("function restoreMessage(", "async function switchChat("),
    section("async function reviewServer(", "async function networkButton("),
    abilities.slice(abilities.indexOf("async function setupProblem("))
  ].join("\n"),ui);
  events.setup_error({payload:reason});
  assert.deepEqual(calls,[]);
  await ui.enterApp(false);
  await new Promise(setImmediate);
  assert.deepEqual(calls,[],"startup must not open a dialog over the composer");
  await nodes["#model-notice button"].onclick();
  assert.deepEqual(calls,["network_servers"]);
  consent = true;
  await nodes[".status"].onclick();
  assert.deepEqual(calls.slice(-2),["approve_server","retry_setup"]);
  ui.restoreMessage("old prompt");
  assert.equal(nodes["#message"].value,"follow-up");
  nodes["#message"].value="";
  ui.restoreMessage("old prompt");
  assert.equal(nodes["#message"].value,"old prompt");
  ui.state.chat = {id:1};
  ui.saveDraft = async()=>true;
  let loaded;
  ui.invoke=()=>new Promise(resolve=>{loaded=resolve;});
  vm.runInNewContext("let switching=false;"+section("async function switchChat(", "async function openChat("),ui);
  ui.toast=()=>{};
  const opening=ui.switchChat(2);
  await new Promise(setImmediate);
  assert.ok(!nodes["#message"].readOnly);
  nodes["#message"].value="typing while loading";
  loaded({id:2,draft:"other chat"});
  assert.equal(await opening,false);
  assert.equal(ui.state.chat.id,1);
  assert.equal(nodes["#message"].value,"typing while loading");
}
startup().catch(e=>{console.error(e);process.exitCode=1;});
async function recovery() {
  const nodes = {}, calls = [];
  const state = {boot:{model:"tabbyapi:fixture",user_services:true,lockdown:false},engine:{status:"asleep",error:"Not answering"}};
  const $ = name => name === "#naming .setup" || name === "#live .waking" ? null : (nodes[name] ??= {});
  const ui = {state,$,resting(){},toast(){},awake:()=>false,invoke:async cmd=>calls.push(cmd),
    confirmDialog:async()=>false,changeLockdown:()=>calls.push("lockdown"),openPage:()=>calls.push("models")};
  vm.runInNewContext(app.slice(app.indexOf("function showEngine()"),app.indexOf("// ── First run")),ui);
  ui.showEngine();
  assert.equal($("#model-notice").hidden,false);
  assert.equal($("#reconnect").hidden,false);
  assert.equal($("#start-tabby").hidden,false);
  await $("#start-tabby").onclick();
  assert.deepEqual(calls,[],"decline must not start a service");
  await $("#reconnect").onclick();
  assert.deepEqual(calls,["retry_setup"]);
  state.engine = {status:"error",error:"Review address",review:true};
  ui.showEngine();
  assert.equal($("#model-details").textContent,"Review server…");
  state.engine = {status:"ready",error:""};
  ui.showEngine();
  assert.equal($("#model-notice").hidden,true);
  state.boot = {model:"",lockdown:true,user_services:true};
  state.engine = {status:"idle",error:""};
  ui.showEngine();
  assert.equal($("#model-notice").hidden,false);
  assert.equal($("#leave-lockdown").hidden,false);
  assert.equal($("#start-tabby").hidden,true);
  assert.equal($("#local-port").hidden,true);
  assert.equal($("#reconnect").hidden,true);
}
recovery().catch(e=>{console.error(e);process.exitCode=1;});
vm.runInNewContext(fs.readFileSync(require.resolve("../ui/activity.js"), "utf8"), context);
for (const mode of ["auto","unsafe"]) for (const verb of ["Ran","Starting"]) {
  const label = `${verb} without asking (${mode} mode): Run: df`;
  assert.equal(context.actionFor(label)[0], "command");
  const history = context.splitHistory(`› ${label}\n-h\n✓ OK\nDone`);
  assert.equal(history.text, "Done");
  assert.equal(history.lines.length, 2);
}
vm.runInNewContext(fs.readFileSync(require.resolve("../ui/text.js"), "utf8"), context);
for (const hud of [false,true]) {
  const reply=context.renderReply("  ## **Title**\n- **Bold** and _italic_\n- `--a`\n3. nice\n\n```sh\n**raw** <test>\n```\n[site](https://example.com)",hud);
  assert.ok(reply.includes("<b>Title</b>"));
  assert.ok(reply.includes("<b>Bold</b> and <i>italic</i>"));
  assert.ok(reply.includes("**raw** &lt;test&gt;"));
  assert.ok(reply.includes(hud?"<tt>--a</tt>":"<code>--a</code>"));
  assert.ok(reply.includes(hud?"•":"<ul>"));
  assert.ok(reply.includes(hud?"3.":'value="3"'));
  assert.ok(!context.renderReply("<img src=x onerror=bad>",hud).includes("<img"));
}
for (const hud of [false,true]) {
  const list=context.renderReply("1. **Fruit**\n   - pears\n     - conference\n\n   - figs\n2. Veg\n\t- leeks\n- end",hud);
  assert.equal(list, hud ?
    ["1.  <b>Fruit</b>","  •  pears","    •  conference","  •  figs","2.  Veg","    •  leeks","•  end"]
      .map(l=>l.replace(/\S+/,'<span foreground="#9fe0ff">$&</span>')).join("\n") :
    '<ol><li value="1"><b>Fruit</b><ul><li>pears<ul><li>conference</li></ul></li><li>figs</li></ul></li><li value="2">Veg<ul><li>leeks</li></ul></li></ol><ul><li>end</li></ul>');
}
for (const hud of [false,true]) {
  const table="| Drive | Free |\n|---|--:|\n| `a\\|b` | <1 GB |\n| Main |";
  assert.equal(context.renderReply(`Drives:\n${table}\nDone\n\n${table}`,hud), hud ?
    ["Drives:","<b>Drive</b>  ·  <b>Free</b>\n<tt>a&#124;b</tt>  ·  &lt;1 GB\nMain  ·  ","Done","<b>Drive</b>  ·  <b>Free</b>\n<tt>a&#124;b</tt>  ·  &lt;1 GB\nMain  ·  "].join("\n\n") :
    ["<p>Drives:</p>","<p>Done</p>",""].join("<table><tr><th>Drive</th><th>Free</th></tr><tr><td><code>a&#124;b</code></td><td>&lt;1 GB</td></tr><tr><td>Main</td><td></td></tr></table>"));
  assert.ok(!context.renderReply("one | two\nthree | four",hud).includes("<t"));
}
const part = (start,end) => app.slice(app.indexOf(start),app.indexOf(end,app.indexOf(start)));
async function chatList() {
  const nav = {dataset:{},replaceChildren(...rows){this.rows=rows;}};
  const ui = {state:{},recentVersion:0,searchRecent(){},ago:()=>"now",invoke:async()=>[{id:7,title:"Plans"}],
    $:()=>nav,h:(tag,attrs,...kids)=>({tag,...attrs,kids})};
  vm.runInNewContext(part("async function refreshChats(","function show("),ui);
  await ui.refreshChats();
  assert.deepEqual(nav.rows[0].kids.filter(k=>k.tag==="button").map(k=>k.class),["title","del"],"Tab reaches a chat and its delete button");
}
chatList().catch(e=>{console.error(e);process.exitCode=1;});
async function modelsBack() {
  const keys = [], back = {}, drawer = {inert:true};
  const ui = {state:{page:"chat"},drawer,settingsCategory:"General",
    renderSettings(){},renderModels(){},show(page){ui.state.page=page;},openDrawer(){drawer.inert=true;},
    $:name=>name==="#models-back"?back:null,document:{addEventListener:(_,fn)=>keys.push(fn)}};
  vm.runInNewContext(part("async function openPage(","let meTimer")+part('document.addEventListener("keydown", e => {','document.addEventListener("visibilitychange"'),ui);
  const escape = async()=>{keys[0]({key:"Escape"});await new Promise(setImmediate);};
  for (const from of ["settings","chat"]) {
    await ui.openPage(from);
    await ui.openPage("models");
    await ui.openPage("models"); // Lockdown redraws the open page
    drawer.inert = false;
    await escape();
    assert.equal(ui.state.page,"models","Escape closes the open drawer first");
    await escape();
    assert.equal(ui.state.page,from);
    await ui.openPage("models");
    await back.onclick();
    assert.equal(ui.state.page,from);
  }
}
modelsBack().catch(e=>{console.error(e);process.exitCode=1;});
async function dialogFocus() {
  let focused = "message";
  const document = {activeElement:{focus(){focused="message";}},body:{append(){}}};
  let submit;
  const ui = {document,h:(tag,attrs)=>{
    if (tag==="form") submit = attrs.onsubmit;
    return {focus(){focused="dialog";},remove(){focused="nothing";},addEventListener(){}};
  }};
  vm.runInNewContext(part("function confirmDialog(","let toastTimer"),ui);
  const answer = ui.confirmDialog("Turn on Lockdown?","","Go offline");
  assert.equal(focused,"dialog");
  submit({preventDefault(){}});
  assert.equal(await answer,true);
  assert.equal(focused,"message","typing continues in the message box");
}
dialogFocus().catch(e=>{console.error(e);process.exitCode=1;});
{
  const note = {style:{},replaceChildren(){}}, box = {top:700,height:56};
  const ui = {innerHeight:780,clearTimeout(){},setTimeout(){},h(){},
    $:name=>name==="#toast"?note:{getBoundingClientRect:()=>box}};
  vm.runInNewContext(app.slice(app.indexOf("let toastTimer")).split("\n}\n")[0]+"\n}",ui);
  ui.toast("Reply stopped");
  assert.ok(780-parseInt(note.style.bottom,10)<box.top,"the note stays clear of the message box");
  box.top = box.height = 0; // Settings, or setup
  ui.toast("Saved");
  assert.equal(note.style.bottom,"");
}
