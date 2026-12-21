"use strict";

// Plain links and visible sections also work with JavaScript disabled.
for (const group of document.querySelectorAll("[data-switch]")) {
  const list=group.querySelector(".choices");
  const links=[...list.querySelectorAll("a")];
  const panels=[...group.querySelectorAll(".view")];
  function select(index) {
    links.forEach((link,i)=>{
      link.setAttribute("aria-selected",String(i===index));
      link.tabIndex=i===index?0:-1;
      panels[i].hidden=i!==index;
    });
  }
  list.setAttribute("role","tablist");
  list.setAttribute("aria-label",list.dataset.label);
  links.forEach((link,i)=>{
    link.setAttribute("role","tab");
    link.setAttribute("aria-controls",panels[i].id);
    panels[i].setAttribute("role","tabpanel");
    panels[i].setAttribute("aria-labelledby",link.id);
    panels[i].tabIndex=0;
    link.addEventListener("click",event=>{
      if(event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      event.preventDefault();
      select(i);
    });
    link.addEventListener("keydown",event=>{
      const n=links.length;
      const next={ArrowRight:(i+1)%n,ArrowLeft:(i+n-1)%n,Home:0,End:n-1," ":i}[event.key];
      if(!Number.isInteger(next))return;
      event.preventDefault();
      select(next);
      links[next].focus();
    });
  });
  function followHash(){
    const index=links.findIndex(link=>link.hash===location.hash);
    if(index!==-1) select(index);
  }
  select(0);
  followHash();
  window.addEventListener("hashchange",followHash);
}

const copy=document.querySelector("[data-copy]");
const message=document.querySelector("#copied");
const promptSection=document.querySelector("#prompt");
const content=promptSection.querySelector("pre");
copy.hidden=false;
copy.addEventListener("click",async()=>{
  copy.disabled=true;
  try {
    await navigator.clipboard.writeText(content.textContent);
    message.textContent=copy.dataset.ok;
    copy.querySelector("span").textContent=copy.dataset.ok;
    setTimeout(()=>{
      copy.querySelector("span").textContent=copy.dataset.original;
      message.textContent="";
      copy.disabled=false;
    },2000);
  } catch {
    promptSection.open=true;
    content.focus();
    window.getSelection()?.selectAllChildren(content);
    message.textContent=copy.dataset.fail;
    copy.disabled=false;
  }
});
copy.dataset.original=copy.querySelector("span").textContent;
