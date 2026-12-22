Object.assign(config,{name:"Nova",model_label:"Qwen3 · 1.7B",color:"#ade5ff"});
chats[1].title="Night photography";
chats[1].turns=[["How do I capture the stars tonight?",
  "Start with a tripod and a wide lens. Try **15 seconds at f/2.8, ISO 1600**. Turn off autofocus and use the brightest star to focus manually."],
  ["What if the stars leave trails?","Shorten the exposure to **8 seconds** and double the ISO. Zoom in on one corner to check the result."]];
chats[2].title="Weekend route";
chats[2].turns=[["Where should we stop?","Try the lake just before sunset."]];
chats[2].draft="";
const simulate=window.__TAURI__.core.invoke;
window.__TAURI__.core.invoke=async(k,a)=>{
  if(k==="boot"){events.ready({payload:config.model});return config}
  if(k==="me")return "I like short answers and taking photos at night.";
  if(k==="new_chat"){
    const item={id:chats.length,title:"New chat",turns:[],draft:""};
    chats.push(item);return structuredClone(item);
  }
  if(k==="send"){
    const i=sent.push(a)-1,chat=chats[a.chat],text="This is a preview. Your message stays in this tab.";
    chat.turns.push([a.message,text]);
    setTimeout(()=>{emitRun({kind:"reply",text},i);emitRun({kind:"done",chat:structuredClone(chat)},i)},350);
    return;
  }
  return simulate(k,a);
};
window.previewScreen=async screen=>{
  if(screen==="Asleep")events.asleep({payload:"Waiting for your local model"});
  else events.ready({payload:config.model});
  if(screen==="Chat"||screen==="Asleep")return openChat(1);
  if(screen==="Models")return openPage("models");
  return openPage("settings",screen==="Access"?"Access":"General");
};
