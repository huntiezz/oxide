// Progressive enhancement. Navigation and every example are also in the HTML.
(() => {
  'use strict';
  const $ = (s, root = document) => root.querySelector(s);
  const all = (s, root = document) => Array.from(root.querySelectorAll(s));
  const small = matchMedia('(max-width:820px)');
  const toc = $('.contents');
  const fit = () => { toc.open = !small.matches; };
  fit();
  small.addEventListener('change',fit);
  const here = $('.contents [aria-current]');
  if (here && toc.open && here.getBoundingClientRect().bottom > innerHeight - 28) {
    toc.scrollTop += here.getBoundingClientRect().top - innerHeight * .42;
  }
  for (const [index, group] of all('.group-tabs').entries()) {
    const sections = all('.tab-pane', group);
    const menu = document.createElement('div');
    menu.className='tab-rail';
    menu.setAttribute('role','tablist');
    menu.setAttribute('aria-label','Platform');
    const tabs = sections.map((pane,i)=>{
      const b = document.createElement('button');
      b.type='button';
      b.id='os-tab-'+index+'-'+i;
      b.textContent=pane.dataset.tab;
      b.setAttribute('role','tab');
      b.setAttribute('aria-controls',pane.id='os-page-'+index+'-'+i);
      pane.setAttribute('role','tabpanel');
      pane.setAttribute('aria-labelledby',b.id);
      pane.tabIndex=0;
      menu.append(b);
      return b;
    });
    function select(i,focus=false) {
      sections.forEach((pane,n)=>{
        pane.hidden=n!==i;
        tabs[n].setAttribute('aria-selected',String(n===i));
        tabs[n].tabIndex=n===i?0:-1;
      });
      if(focus) tabs[i].focus({preventScroll:true});
    }
    tabs.forEach((b,i)=>{
      b.addEventListener('click',()=>select(i));
      b.addEventListener('keydown',event=>{
        const to={ArrowLeft:(i+tabs.length-1)%tabs.length,ArrowRight:(i+1)%tabs.length,Home:0,End:tabs.length-1}[event.key];
        if(to===undefined)return;
        event.preventDefault();
        select(to,true);
      });
    });
    group.prepend(menu);
    const platform = /Mac/i.test(navigator.platform) ? 'macOS' : /Linux/.test(navigator.platform) ? 'Linux' : 'Windows';
    select(Math.max(0,sections.findIndex(pane=>pane.dataset.tab===platform)));
  }
  for(const copy of all('.copy')){
    if(!navigator.clipboard) break;
    copy.hidden=false;
    const source=$('code',copy.closest('.block-code'));
    copy.setAttribute('aria-label','Copy '+copy.previousElementSibling.textContent);
    copy.addEventListener('click',async()=>{
      try{await navigator.clipboard.writeText(source.textContent);copy.textContent='Copied';}
      catch {
        const range=document.createRange(),selection=getSelection();
        range.selectNodeContents(source);
        selection.removeAllRanges();
        selection.addRange(range);
        copy.textContent='Selected';
      }
      setTimeout(()=>copy.textContent='Copy',1700);
    });
  }
  const anchors=all('.guide-local nav a');
  if(anchors.length>0){
    const headings=anchors.map(a=>document.getElementById(a.hash.substring(1)));
    let frame;
    function active(){
      frame=0;
      let i=headings.findLastIndex(h=>h && h.getBoundingClientRect().top<innerHeight*.34);
      if(innerHeight+scrollY>=document.documentElement.scrollHeight-4)i=headings.length-1;
      anchors.forEach((a,n)=>{
        if(n===i)a.setAttribute('aria-current','location');
        else a.removeAttribute('aria-current');
      });
    }
    addEventListener('scroll',()=>{if(!frame) frame=requestAnimationFrame(active)},{passive:true});
    active();
  }
  const button=$('.doc-find'),dialog=$('#doc-palette'),input=$('input',dialog),list=$('nav',dialog);
  const norm=s=>s.normalize('NFKC').toLowerCase();
  let pages;
  function show(){
    const terms=norm(input.value.trim()).split(/\s+/);
    const results=[];
    list.replaceChildren();
    for(const entry of pages||[]){
      const title=norm(entry.title),body=norm(entry.text);
      let score=0, matched=true;
      for(const query of terms){
        if(title.includes(query))score+=8;
        else if(body.includes(query))score+=1;
        else{ matched=false; break; }
      }
      if(matched)results.push({entry,score});
    }
    results.sort((a,b)=>b.score-a.score);
    for(const {entry} of results){
      const a=document.createElement('a');
      a.href=entry.url;
      a.textContent=entry.title;
      const blurb=document.createElement('small');
      let start=Math.max(0,norm(entry.text).indexOf(terms[0])-33);
      if(start>0) start=entry.text.lastIndexOf(' ',start)+1;
      blurb.textContent=(start?'…':'')+entry.text.slice(start,start+150);
      a.append(blurb);
      list.append(a);
    }
    if(!results.length){
      const p=document.createElement('p');
      p.textContent='No matching guides. Try a command name or a file type.';
      list.append(p);
    }
    list.scrollTop=0;
  }
  async function search(){
    if(dialog.open)return;
    dialog.showModal();
    input.value='';
    input.focus();
    if(!pages){
      list.textContent='Loading guides…';
      try {
        const r=await fetch('/assets/docs-index.json');
        if(!r.ok)throw Error();
        pages=await r.json();
      }catch{
        pages=all('.contents a').map(a=>({url:a.getAttribute('href'),title:a.textContent,text:'Open guide'}));
      }
    }
    show();
  }
  button.hidden=false;
  button.addEventListener('click',search);
  input.addEventListener('input',show);
  $('button',dialog).addEventListener('click',()=>dialog.close());
  dialog.addEventListener('click',event=>{if(event.target===dialog)dialog.close()});
  document.addEventListener('keydown',event=>{
    if(event.isComposing)return;
    if(dialog.open){
      if(event.key==='Enter'&&event.target===input){$('a',list)?.click();return}
      if(!['ArrowDown','ArrowUp'].includes(event.key))return;
      const items=[input,...all('a',list)];
      event.preventDefault();
      items[(items.indexOf(event.target)+(event.key==='ArrowDown'?1:-1)+items.length)%items.length].focus();
    }else if((event.key==='/'&&!event.altKey&&!event.ctrlKey&&!event.metaKey) || (event.key.toLowerCase()==='k'&&(event.ctrlKey||event.metaKey))){
      event.preventDefault();search();
    }
  });
})();
