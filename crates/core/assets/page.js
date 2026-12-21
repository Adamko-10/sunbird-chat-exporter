const q=document.getElementById("search"),msgs=[...document.querySelectorAll(".msg,.sys")];
let t;q.addEventListener("input",()=>{clearTimeout(t);t=setTimeout(()=>{const v=q.value.toLowerCase();
for(const m of msgs)m.classList.toggle("hidden",!!v&&!m.textContent.toLowerCase().includes(v));},200);});
const pick=document.getElementById("chan-pick");
if(pick){const show=()=>{const c=pick.value;for(const s of document.querySelectorAll(".chan-sec"))s.classList.toggle("hidden",!!c&&s.dataset.chan!==c);
document.getElementById("chan-list")?.classList.toggle("hidden",!!c);try{history.replaceState(null,"",c?"#c"+c:location.pathname+location.search);}catch{}scrollTo(0,0);};pick.addEventListener("change",show);
const h=location.hash.slice(2);if(h&&[...pick.options].some(o=>o.value===h)){pick.value=h;show();}
document.addEventListener("click",e=>{const a=e.target.closest&&e.target.closest("#chan-list a[href^='#c']");if(a){e.preventDefault();pick.value=a.getAttribute("href").slice(2);show();}});}
