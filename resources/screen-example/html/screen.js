// The page side: an ordinary web page. Script messages arrive as `message` events.
const clock = document.getElementById('clock');
const text = document.getElementById('text');
const press = document.getElementById('press');

const tick = () => { clock.textContent = new Date().toLocaleTimeString([], { hour12: false }); };
setInterval(tick, 1000);
tick();

window.addEventListener('message', ({ data }) => {
    if (data.type === 'say' && data.text) text.textContent = data.text;
});

let count = 0;
press.addEventListener('click', async () => {
    count += 1;
    const answer = await fetch(`https://${GetParentResourceName()}/pressed`, { method: 'POST', body: JSON.stringify({ count }) });
    press.textContent = (await answer.json()).text;
});
