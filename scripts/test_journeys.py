"""Exercise the real desktop UI with synthetic IPC. No external pages or user profiles."""
import argparse
import json
from pathlib import Path
import shutil
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


ROOT = Path("desktop/ui").resolve()
FIXTURE = """
window.events = {}; window.sent = []; window.faults = []; window.calls = [];
window.chats = [null,
  {id:1,title:"Original",turns:[["A question","A reply"]],draft:""},
  {id:2,title:"Other",turns:[["Rare phrase","Search result"]],draft:"Other draft"}];
const config = {model:"tabbyapi:fixture",model_label:"Fixture",user_services:true,
  name:"Fixture",shape:"cube",color:"#ffffff",tour:[],permission_mode:"safe",
  changelog:"## Test version",research:"quick",version:"test",lockdown:true,
  software_rendering:true};
window.__TAURI__ = {event:{listen:(name,f)=>events[name]=f},core:{invoke:async (k,a)=>{
  calls.push(k);
  switch(k) {
    case "boot": events.asleep({payload:"Waiting for fixture"}); return config;
    case "chats": return chats.slice(1).map(c=>({id:c.id,title:c.title,pinned:!!c.pinned,updated:Math.floor(Date.now()/1000)-300}));
    case "pin_chat": chats[a.id].pinned=a.pinned; return;
    case "open_chat": return structuredClone(chats[a.id]);
    case "save_draft": chats[a.id].draft=a.draft; return;
    case "send": sent.push(a); return;
    case "stop": return true;
    case "can_start_tabby": return !window.reviewFixture;
    case "search_chats": return a.scope===1?[]:[{id:2,title:"Other",turn:0,reply:false,snippet:"Rare phrase"}];
    case "settings": case "look_now": return config;
    case "abilities": return {rules:{},skills:[],blocked:["web_search"]};
    case "list_routines": return {routines:[],activity:[]};
    case "tool_receipts": return ["#1 verified change"];
    case "model_list": return [{id:config.model,label:"Fixture",current:true,installed:true,fits:true}];
    case "network_servers": return window.reviewFixture ?
      {urls:["https://fixture.invalid"],saved:"https://fixture.invalid",warning:"Fixture server only."} : {urls:[]};
    case "scene": return {preview:false,lockdown:true};
    case "ui_log": if (!a.message.startsWith("sound:")) faults.push(a.message); return;
    default: return {};
  }
}}};
window.emitRun=(event,i=sent.length-1)=>events.run({payload:{...sent[i],event}});
"""


def serve(route):
    url = urlsplit(route.request.url)
    path = (ROOT / url.path.lstrip("/")).resolve()
    if url.netloc != "fixture.invalid" or not path.is_relative_to(ROOT) or not path.is_file():
        return route.abort()
    route.fulfill(path=path)


def journey(page, output):
    q = page.locator
    box = q("#message")
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.route("**/*", serve)
    page.add_init_script(FIXTURE)
    page.goto("http://fixture.invalid/index.html")
    inventory = {}

    def click(label):
        page.get_by_role("button", name=label, exact=True).first.click()

    def capture(name):
        assert not errors, errors
        assert not page.evaluate("faults"), page.evaluate("faults")
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        controls = page.locator("button:visible,input:visible,select:visible,textarea:visible").evaluate_all("""
          els=>els.filter(e=>e.type!=='range').map(e=>({
            control:e.id||e.className||e.getAttribute('aria-label')||e.innerText||e.tagName,
            radius:getComputedStyle(e).borderTopLeftRadius
          }))""")
        inventory[name] = controls
        (output/"controls.json").write_text(json.dumps(inventory, indent=2))
        expected = page.evaluate("""['--control','--surface'].map(name=>
          getComputedStyle(document.documentElement).getPropertyValue(name).trim())""")
        assert expected == ["9px", "14px"], expected
        unexpected = [c for c in controls if c["radius"] not in ["0px",*expected]]
        assert not unexpected, unexpected
        page.screenshot(path=output / (name + ".png"), animations="disabled")

    expect(box).to_have_attribute("placeholder", "Message Fixture")
    sidebar = q("#chats").bounding_box()
    footer = q("#chats .side-links").bounding_box()
    assert 0 <= sidebar["y"] + sidebar["height"] - footer["y"] - footer["height"] <= 16
    assert q(".history-search").bounding_box()["y"] < footer["y"]
    def notice_position():
        notice = q("#model-notice").bounding_box()
        composer = q("#composer").bounding_box()
        assert abs(notice["x"] + notice["width"]/2 - composer["x"] - composer["width"]/2) < 1
        assert 4 <= composer["y"] - notice["y"] - notice["height"] <= 10
        expect(q("#toast")).to_be_hidden()
        expect(q("#chat-note")).to_be_hidden()
    notice_position()
    expect(q(".chat-dock .twyn-words")).not_to_have_text("asleep")
    rows = q(".chat-item")
    expect(rows.first.locator(".when")).to_have_text("5m")
    rows.last.click(button="right")
    click("Pin chat")
    expect(rows.first).to_contain_text("Other")
    expect(rows.first.locator(".chat-pin")).to_be_visible()
    expect(rows.last).to_have_class("chat-item on")
    capture("00-pinned")
    assert page.evaluate("""() => {
      const list = document.querySelector('.messages');
      list.append(twynMsg('One more line of text.\\n\\n'.repeat(48)));
      list.scrollTop = list.scrollHeight;
      const bottom = list.getBoundingClientRect().bottom;
      return list.scrollTop>0 && getComputedStyle(list).maskImage !== 'none' &&
        list.lastElementChild.getBoundingClientRect().bottom <= bottom - 30 &&
        bottom < document.querySelector('#composer').getBoundingClientRect().top;
    }""")
    page.evaluate("document.querySelector('.messages').scrollTop -= 130")
    capture("00-fade")
    page.evaluate("document.querySelector('.messages').lastElementChild.remove()")
    rows.first.click(button="right")
    click("Unpin chat")
    expect(rows.first).to_contain_text("Original")
    box.click()
    page.keyboard.type("test")
    box.press("Enter")
    expect(box).to_have_value("test")
    expect(q("#toast")).to_be_hidden()
    assert not page.evaluate("sent.length")
    capture("01-offline")
    click("Wake")
    expect(page.get_by_text("Wake your local model?")).to_be_visible()
    capture("02-confirm")
    click("Cancel")
    assert not page.evaluate("calls.includes('start_tabby')")
    # A retry can discover a saved network address only after the click.
    # Never open it automatically on startup, or approve it without consent.
    page.evaluate("window.reviewFixture=true; state.boot.lockdown=false")
    click("Wake")
    page.wait_for_function("calls.includes('retry_setup')")
    expect(q("#reconnect")).to_be_hidden()
    expect(q("#model-notice span")).to_have_text("Waking up…")
    notice_position()
    capture("02-waking")
    page.evaluate("events.setup_error({payload:{message:'Review address',review:true}})")
    allow = page.get_by_role("button", name="Allow for this session")
    expect(allow).to_be_visible()
    expect(allow).to_be_disabled()
    assert not page.evaluate("calls.includes('approve_server')")
    q(".modal input[type=checkbox]").check()
    allow.click()
    page.wait_for_function("calls.filter(c=>c==='retry_setup').length===2")
    assert page.evaluate("calls.filter(c=>c==='approve_server').length===1")
    notice_position()
    expect(q("#reconnect")).to_be_hidden()
    page.evaluate("window.reviewFixture=false; state.boot.lockdown=true")
    page.evaluate("events.ready({payload:'tabbyapi:fixture'})")
    expect(q("#model-notice")).to_be_hidden()
    expect(box).to_be_focused()
    expect(q(".status.ready")).to_have_css("clip-path", "inset(50%)")
    expect(q("#page-chat .twyn-glass")).not_to_have_css("filter", "none")
    capture("02-ready")
    page.keyboard.type(" again")
    box.press("Enter")
    page.wait_for_function("sent.length===1")
    assert page.evaluate("sent[0].message") == "test again"
    page.evaluate(r"""() => {
      document.querySelector('.messages').append(twynMsg(
        '› Searched: sky\n› Opened https://example.org/x\n✗ Failed: Opened https://example.org/x · #3\n' +
        '✓ Source: https://example.org/sky\tNight sky\n✓ Research: standard · 2 searches attempted\nAnswer'));
    }""")
    research = q(".sources-only")
    expect(research.locator("summary")).to_have_text("Searched the web · 1 source")
    expect(q(".activity.attention")).to_have_count(0)
    research.locator("summary").click()
    expect(research.locator(".activity-lines")).to_have_text("Night sky")
    research.locator("a").click()
    assert page.evaluate("calls.includes('open_link')")
    capture("02-sources")
    page.evaluate("emitRun({kind:'reply',text:'Hi'})")
    box.click()
    page.keyboard.type("next")
    box.press("Shift+Enter")
    page.keyboard.type("line")
    capture("03-streaming")
    page.evaluate("emitRun({kind:'done',chat:chats[1]})")
    expect(box).to_have_value("next\nline")
    q("[data-page=settings]").click()
    for label in ["Access", "Routines", "Sound & display", "Integrations", "Updates", "Help", "General"]:
        click(label)
        expect(q(".settings-panel")).to_have_attribute("aria-label", label)
        capture("04-" + label.lower().replace(" & ", "-"))
        if label == "Access":
            click("Review")
            expect(page.get_by_text("#1 verified change")).to_be_visible()
            capture("05-activity")
    click("Change")
    q("#model-advanced summary").click()
    expect(q("#leave-lockdown")).to_be_visible()
    capture("06-models")
    q("#models-back").click()
    q(".chat-item").first.click()
    expect(box).to_have_value("next\nline")
    q(".history-search input").fill("rare")
    q(".history-hit").first.click()
    expect(box).to_have_value("Other draft")
    expect(q(".history-match")).to_contain_text("Rare phrase")
    capture("07-search")
    q(".history-search input").fill("")
    q(".chat-item").first.click()
    expect(box).to_have_value("next\nline")
    box.press("Enter")
    page.wait_for_function("sent.length===2")
    box.fill("still typing")
    page.evaluate("emitRun({kind:'failed',message:'Fixture failure'})")
    expect(box).to_have_value("still typing")
    box.press("Enter")
    page.wait_for_function("sent.length===3")
    box.fill("next idea")
    box.press("Escape")
    expect(q("#send-btn")).to_have_attribute("aria-label", "Send")
    page.evaluate("emitRun({kind:'reply',text:'STALE'},1)")
    expect(box).to_have_value("next idea")
    expect(q(".messages")).not_to_contain_text("STALE")
    capture("08-cancel")
    box.fill("/abilities")
    box.press("Enter")
    expect(q("#abilities")).to_be_visible()
    capture("09-abilities")
    # Empty recommendations must not select or start an oversized model.
    page.evaluate("""() => {
        document.querySelector('#toast').hidden=true;
        document.querySelector('#app').hidden=true;
        document.querySelector('#intro').hidden=false;
        intro.data={choices:[],recommended:""}; showChoices();
    }""")
    expect(q("#pick")).to_be_hidden()
    expect(q("#manual")).to_be_visible()
    page.keyboard.press("ArrowLeft")
    assert not page.evaluate("calls.includes('use_model')")
    capture("10-low-memory")


def main():
    if not __debug__:
        raise RuntimeError("Journey checks require assertions")
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    parser.add_argument("--browser", choices=["chromium", "webkit"], default="chromium")
    args = parser.parse_args()
    with sync_playwright() as pw:
        options = {}
        if args.browser == "chromium" and shutil.which("chromium"):
            options["executable_path"] = shutil.which("chromium")
        browser = getattr(pw, args.browser).launch(**options)
        for width, height in [(1180, 780), (760, 540), (860, 600)]:
            dest = args.output / f"{args.browser}-{width}x{height}"
            dest.mkdir(parents=True, exist_ok=False)
            context = browser.new_context(viewport=dict(width=width, height=height),
                                          service_workers="block", reduced_motion="reduce")
            context.tracing.start(screenshots=True, snapshots=True)
            page = context.new_page()
            page.set_default_timeout(8000)
            try:
                journey(page, dest)
                print(dest.name, "passed", flush=True)
            except Exception:
                page.screenshot(path=dest / "failure.png", timeout=3000)
                raise
            finally:
                context.tracing.stop(path=dest / "trace.zip")
                context.close()
        browser.close()


if __name__ == "__main__":
    main()
