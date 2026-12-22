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
  const nodes = {"#app":{hidden:true},".status":{},"#model-details":{},"#message":{value:"follow-up"},".messages":{append:()=>{}}};
  const events = {}, calls = [];
  let consent = false;
  const ui = {
    state:{engine:{}, boot:{model:"tabbyapi:fixture"}},
    listen:(name,fn)=>{events[name]=fn;}, $:name=>nodes[name],
    h:()=>({}), userMsg:()=>({}), grow(){},saveDraft(){},
    showEngine(){},finishWake(){},applyPolicy(){},refreshChats:async()=>[],newChat:async()=>{},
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
  await nodes["#model-details"].onclick();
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
  const state = {page:"chat",boot:{model:"tabbyapi:fixture",user_services:true,lockdown:false},engine:{status:"asleep",error:"Not answering"}};
  const $ = name => name === "#naming .setup" || name === "#live .waking" ? null : (nodes[name] ??= {});
  const ui = {state,$,document:{hasFocus:()=>false},setTimeout(){},clearTimeout(){},resting(){},toast(){},focusChat(){},awake:()=>false,invoke:async cmd=>cmd==="can_start_tabby"?false:calls.push(cmd),
    confirmDialog:async()=>false,changeLockdown:()=>calls.push("lockdown"),openPage:()=>calls.push("models")};
  vm.runInNewContext(app.slice(app.indexOf("function showEngine()"),app.indexOf("// ── First run")),ui);
  ui.showEngine();
  assert.equal($("#model-notice").hidden,false);
  assert.equal($("#reconnect").textContent,"Wake");
  assert.equal($("#start-tabby").hidden,false);
  await $("#start-tabby").onclick();
  assert.deepEqual(calls,[],"decline must not start a service");
  await $("#reconnect").onclick();
  assert.deepEqual(calls,["retry_setup"]);
  assert.equal($("#reconnect").hidden,true);
  await $("#reconnect").onclick();
  assert.deepEqual(calls,["retry_setup"]);
  ui.finishWake();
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
  assert.equal($("#reconnect").textContent,"Choose a model");
}
recovery().catch(e=>{console.error(e);process.exitCode=1;});
async function setup() {
  const events = {}, calls = [], nodes = {};
  const node = () => ({value:"",style:{},classList:{toggle(){},contains:()=>true},addEventListener:(name,fn)=>{events[name]=fn;},focus(){}});
  const ui = {
    state:{engine:{}, boot:{}}, $:name=>nodes[name]??=node(), listen:(name,fn)=>{events[name]=fn;},
    document:{querySelector(){},addEventListener:(name,fn)=>{events[name]=fn;}},
    h:(tag,props,...children)=>({tag,props,children:children.flat()}), glass:(_,look)=>{calls.push(["glass",look]);return {stop(){}};},
    toast(){}, setTimeout(){}, stage(){}, resting(){}, fillWaking(){}, awake:()=>true,
    checkCapacity:async m=>m, confirmDialog:async()=>true, enterApp:async()=>{calls.push(["enterApp"]);},
    invoke:async(name,args)=>{calls.push([name,args]);return {shape:"cube",color:"#fff"};}
  };
  const section=(start,end)=>app.slice(app.indexOf(start),app.indexOf(end,app.indexOf(start)));
  vm.runInNewContext([
    section("const intro = ", "function stage(").replace("const","var"),
    section('listen("setup"', "// The chosen model's server"),
    section("function showEngine(", "// ── First run"),
    section('document.addEventListener("keydown"', '$("#retry")'),
    section("async function wake(", "/** Every model"),
    section("async function runIntro(", "  // 1. The scan")+"}",
    section("function modelRow(", "async function renderModels(")
  ].join("\n"),ui);
  const settle=async()=>{await new Promise(setImmediate);return calls.splice(0);};
  ui.intro.data={choices:[{id:"a"},{id:"b"}]};
  ui.intro.pick=1;

  // Enter chooses a twyn, except on a button, which does its own thing.
  events.keydown({key:"Enter",target:{closest:()=>({})}});
  assert.equal((await settle()).length,0);
  events.keydown({key:"Enter",target:{closest:()=>null}});
  assert.equal((await settle()).find(c=>c[0]==="use_model")[1].id,"b");

  // A download says how much is left.
  let now=0;
  const GB=1024**3;
  ui.Date={now:()=>now};
  const step=(done,at)=>{now=at;events.setup({payload:{stage:"Downloading the model",percent:0,done,total:5*GB}});return ui.state.engine.detail;};
  assert.equal(step(GB,0),"1.0 of 5.0 GB");
  assert.equal(step(2*GB,60000),"2.0 of 5.0 GB · about 3 min left");

  // Named before it's ready, it wakes by itself.
  nodes["#name-input"].value="Nova";
  nodes["#wake"].onclick();
  assert.equal(nodes["#wake"].disabled,true);
  await settle();
  ui.state.engine={status:"ready"};
  ui.showEngine();
  assert.deepEqual((await settle()).map(c=>c[0]),["finish_intro","enterApp"]);

  // A twyn picked from the full list comes without a shape, so its own is looked up.
  await ui.choose({id:"c",label:"C"});
  assert.equal((await settle()).find(c=>c[0]==="glass")[1].shape,"cube");

  // Closed during setup: back to the chosen twyn and its name, not to the start.
  ui.state.boot={model:"d",model_label:"D",name:"Nova"};
  await ui.runIntro();
  assert.deepEqual((await settle()).map(c=>c[0]),["intro","use_model","look_now","glass"]);
  assert.equal(nodes["#name-input"].value,"Nova");
  assert.equal(nodes["#wake"].disabled,true);

  // Removing a model redraws the list it was removed from.
  let redrawn=0;
  const row=ui.modelRow({id:"a",label:"A",gb:1,installed:true},()=>{},()=>redrawn++);
  await row.children.find(c=>c?.props?.class==="del").props.onclick();
  assert.equal(redrawn,1);
}
setup().catch(e=>{console.error(e);process.exitCode=1;});
context.URL = URL;
context.Map = Map;
vm.runInNewContext(fs.readFileSync(require.resolve("../ui/activity.js"), "utf8"), context);
assert.deepEqual([...context.researchLinks(["› Opened https://example.org/old", "✓ Page title · #7",
  "› Opened https://example.org/broken", "✗ Failed: Opened https://example.org/broken"])],
  [["https://example.org/old","Page title"]]);
assert.deepEqual([...context.researchLinks(["✓ Source: javascript:alert(1)\tBad",
  "✓ Source: https://example.org/\tFirst", "✓ Source: https://example.org/\tFinal"])],
  [["https://example.org/","Final"]]);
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
  const note = {replaceChildren(){}}, global = {replaceChildren(){}};
  const ui = {state:{page:"chat"},clearTimeout(){},setTimeout(){},h(){},
    $:name=>name==="#toast"?global:note};
  vm.runInNewContext(part("let toastTimer","// ── Start"),ui);
  ui.toast("Reply stopped");
  assert.equal(note.hidden,false);
  assert.equal(global.hidden,true);
  ui.state.page="settings";
  ui.toast("Saved");
  assert.equal(global.hidden,false);
  assert.equal(note.hidden,true);
}
