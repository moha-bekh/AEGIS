(function(){
const D=__DATA__;
const tip=document.getElementById("tip");
const fr=(v)=>v>=100?Math.round(v).toLocaleString(D.loc):v.toLocaleString(D.loc,{maximumSignificantDigits:3});
function hover(el){el.addEventListener("mousemove",e=>{const t=e.target.getAttribute&&e.target.getAttribute("data-t");if(t){tip.textContent=t;tip.hidden=false;tip.style.left=Math.min(e.clientX+12,innerWidth-220)+"px";tip.style.top=(e.clientY+12)+"px"}else tip.hidden=true});el.addEventListener("mouseleave",()=>tip.hidden=true)}
const C={e:"var(--s1)",a:"var(--s2)",o:"var(--s0)",t:"var(--s3)",k:"var(--kv-end)"};
/* horizontal bar panel; rows [label,value,kind]; opts {title,sub,unit,log,ref:[v,label]} */
function hbar(o){
 /* 2026-11-23 redesign: thin bars, rounded data end anchored on the baseline, labels in text ink,
    whole-row hit target, staggered grow-in (CSS .bar, --i) */
 /* best first: direction from o.better, else the subtitle ("shorter/longer = better"), else time/energy units are lower-is-better */
 {const t=(o.sub||"").toLowerCase();let d=o.better==="high"?1:o.better==="low"?-1:/longer|plus long|higher|plus haut/.test(t)?1:/shorter|plus court|lower|plus bas/.test(t)?-1:/^(µs|ms|s|w|µj)$/i.test(o.unit||"")?-1:0;
  if(d&&o.sort!==false)o={...o,rows:[...o.rows].sort((a,b)=>d*(b[1]-a[1]))};}
 const W=300,L=76,R=50,bh=12,g=10,n=o.rows.length,T=o.ref?20:8,H=T+n*(bh+g)+20;
 const vs=o.rows.map(r=>r[1]).concat(o.ref?[o.ref[0]]:[]);
 let lo,hi,x;
 if(o.log){lo=Math.pow(10,Math.floor(Math.log10(Math.min(...vs))));hi=Math.pow(10,Math.ceil(Math.log10(Math.max(...vs))));x=v=>L+(W-L-R)*(Math.log10(v)-Math.log10(lo))/(Math.log10(hi)-Math.log10(lo));}
 else{lo=0;hi=o.max||Math.max(...vs)*1.05;x=v=>L+(W-L-R)*v/hi;}
 let s=`<svg viewBox="0 0 ${W} ${H}" width="100%" role="img" aria-label="${o.title}" class="hb">`;
 const ticks=[];if(o.log){for(let t=lo;t<=hi*1.001;t*=10)ticks.push(t)}else{const st=o.step||Math.pow(10,Math.floor(Math.log10(hi)));for(let t=0;t<=hi;t+=st)ticks.push(t)}
 ticks.forEach((t,k)=>{const xx=x(t);s+=`<line class="gl${k?"":" base"}" x1="${xx}" x2="${xx}" y1="${T-4}" y2="${H-18}"/><text class="tk" x="${xx}" y="${H-5}" text-anchor="middle">${o.tickfmt?o.tickfmt(t):fr(t)}</text>`});
 o.rows.forEach((r,i)=>{const y=T+i*(bh+g),x0=x(lo||0),x1=Math.max(x(r[1]),x0+3),w=x1-x0,rr=Math.min(4,w/2,bh/2);
  const tt=`${r[0]} · ${o.title}: ${fr(r[1])} ${o.unit}`;
  s+=`<g class="row k-${r[2]}" style="--i:${i}" data-t="${tt}"><rect class="hit" x="0" y="${y-g/2}" width="${W}" height="${bh+g}" data-t="${tt}"/>`;
  s+=`<text class="lb" x="${L-8}" y="${y+bh*0.78}" text-anchor="end">${r[0]}</text>`;
  s+=`<path class="bar" d="M${x0} ${y}h${w-rr}a${rr} ${rr} 0 0 1 ${rr} ${rr}v${bh-2*rr}a${rr} ${rr} 0 0 1 -${rr} ${rr}h-${w-rr}z" fill="${C[r[2]]}" data-t="${tt}"/>`;
  s+=`<text class="vl" x="${x1+5}" y="${y+bh*0.78}">${fr(r[1])}</text></g>`});
 if(o.ref){const xx=x(o.ref[0]);s+=`<line class="ref" x1="${xx}" x2="${xx}" y1="${T-6}" y2="${H-18}"/><text class="reft" x="${xx}" y="${T-9}" text-anchor="middle">${o.ref[1]}</text>`}
 s+="</svg>";
 return `<div class="panel"><h3>${o.title}</h3><div class="sub">${o.sub||""}</div>${s}</div>`;
}
function grid(id,list){const el=document.getElementById(id);if(!el)return;el.innerHTML=list.map(hbar).join("");hover(el)}

["loads","sizes","weak","fix","won","cost"].forEach(k=>grid("kg-"+k,D[k]));
/* latency distribution: every displayed frame, EEVDF vs Aegis, 3 rounds pooled */
const box=document.getElementById("k-cdf");if(!box)return;
let L="L3";
function draw(){const svg=box.querySelector("svg"),W=svg.clientWidth,H=svg.clientHeight;if(!W)return;
 const p={l:44,r:14,t:12,b:36},a=D.cdf["aegis-"+L],e=D.cdf["eevdf-"+L],all=a.concat(e);
 const lo=Math.max(5,Math.min(...all)*.9),hi=Math.max(...all)*1.05;
 const x=v=>p.l+(Math.log(v)-Math.log(lo))/(Math.log(hi)-Math.log(lo))*(W-p.l-p.r),y=q=>p.t+(1-q)*(H-p.t-p.b);
 let s="";[5,10,20,50,100,200,500,1000].filter(t=>t>=lo&&t<=hi).forEach(t=>{s+=`<line class="gl" x1="${x(t)}" x2="${x(t)}" y1="${p.t}" y2="${H-p.b}"/><text class="tk" x="${x(t)}" y="${H-p.b+14}" text-anchor="middle">${t}</text>`});
 [0,.5,.99].forEach(q=>{s+=`<line class="gl${q?"":" base"}" x1="${p.l}" x2="${W-p.r}" y1="${y(q)}" y2="${y(q)}"${q===.99?' stroke-dasharray="3 4"':""}/><text class="tk" x="${p.l-6}" y="${y(q)+3}" text-anchor="end">${q===.99?"99 %":q*100+" %"}</text>`});
 s+=`<text class="tk" x="${W-p.r}" y="${H-4}" text-anchor="end">${D.cdfx}</text>`;
 const path=v=>v.map((u,i)=>`${i?"L":"M"}${x(u).toFixed(1)},${y(i/200).toFixed(1)}`).join("");
 s+=`<path d="${path(e)}" fill="none" stroke="var(--s1)" stroke-width="2.2"/><path d="${path(a)}" fill="none" stroke="var(--s2)" stroke-width="2.2"/>`;
 s+=`<circle cx="${x(e[198])}" cy="${y(.99)}" r="4" fill="var(--s1)" stroke="var(--surface)" stroke-width="2"/><circle cx="${x(a[198])}" cy="${y(.99)}" r="4" fill="var(--s2)" stroke="var(--surface)" stroke-width="2"/>`;
 svg.innerHTML=s;
 svg.onmousemove=ev=>{const r=svg.getBoundingClientRect(),q=Math.min(1,Math.max(0,1-(ev.clientY-r.top-p.t)/(H-p.t-p.b))),i=Math.round(q*200);
  tip.textContent=`${Math.round(q*1000)/10} % ${D.frac}: EEVDF ${fr(e[i])} ms · Aegis ${fr(a[i])} ms`;tip.hidden=false;tip.style.left=Math.min(ev.clientX+12,innerWidth-260)+"px";tip.style.top=(ev.clientY+12)+"px"};
 svg.onmouseleave=()=>tip.hidden=true}
box.querySelectorAll("[data-cdf]").forEach(b=>b.onclick=()=>{L=b.dataset.cdf;box.querySelectorAll("[data-cdf]").forEach(z=>z.setAttribute("aria-pressed",z===b?"true":"false"));draw()});
const ro=new ResizeObserver(draw);ro.observe(box.querySelector("svg"));
})();
