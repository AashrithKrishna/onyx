return new Promise(function(resolve){
  var box=document.createElement('div');
  box.style.cssText='position:fixed;pointer-events:none;z-index:2147483647;border:2px solid #ff4d4f;background:rgba(255,77,79,.18);border-radius:4px;display:none';
  document.documentElement.appendChild(box);
  var cur=null, prevCursor=document.documentElement.style.cursor;
  document.documentElement.style.cursor='crosshair';
  function ok(el){return el&&el!==document.documentElement&&el!==document.body&&el!==box;}
  function sel(el){
    var parts=[];
    while(el&&el.nodeType===1&&el!==document.documentElement){
      if(el.id&&/^[A-Za-z][\w-]*$/.test(el.id)&&document.querySelectorAll('#'+el.id).length===1){parts.unshift('#'+el.id);break;}
      var p=el.tagName.toLowerCase(),par=el.parentElement;
      if(par){var same=[].filter.call(par.children,function(c){return c.tagName===el.tagName;});if(same.length>1)p+=':nth-of-type('+(same.indexOf(el)+1)+')';}
      parts.unshift(p);el=par;
      if(document.querySelectorAll(parts.join('>')).length===1)break;
    }
    return parts.join('>');
  }
  function done(v){
    ['mousemove','click','keydown'].forEach(function(t){document.removeEventListener(t,h[t],true);});
    box.remove();document.documentElement.style.cursor=prevCursor;window.__nookZapCancel=null;resolve(v);
  }
  var h={
    mousemove:function(e){cur=e.target;if(!ok(cur)){box.style.display='none';return;}
      var r=cur.getBoundingClientRect();box.style.display='block';
      box.style.left=r.left+'px';box.style.top=r.top+'px';box.style.width=r.width+'px';box.style.height=r.height+'px';},
    click:function(e){e.preventDefault();e.stopPropagation();done(ok(e.target)?sel(e.target):'');},
    keydown:function(e){if(e.key==='Escape'){e.preventDefault();done('');}}
  };
  for(var t in h)document.addEventListener(t,h[t],true);
  window.__nookZapCancel=function(){done('');};
});
