/* Dispatch: one day's issue, laid out as a front page: the day's print, poem (or passage), bird
 * and question, and the dates coming up. Everything is read here: a story opens in place, and
 * only an opened one links out to where it's from. */
(() => {
    const { url, $, esc, webLink } = App;
    // Titles and texts come from the server already escaped, with only <i>, <sub> and <sup> kept.
    const marked = (s) => String(s ?? '');
    const section = (name) => data?.sections?.[name];   // what one of the issue's sections took (dispatch.SECTIONS)
    const plain = (html) => { const el = document.createElement('div'); el.innerHTML = html; return el.textContent; };

    const NIGHT = [19, 7];   // from 7pm to 7am on your clock, the figures, mostly drawn on white, are dimmed

    let data = null;
    let failure = null;

    const day = (iso, opts = { day: 'numeric', month: 'short' }) => new Date(`${iso}T12:00:00Z`).toLocaleDateString('en-GB', { ...opts, timeZone: 'UTC' });

    function ago(iso) {
        if (!iso) return 'never';
        const mins = Math.max(0, Math.round((Date.now() - new Date(iso)) / 60000));
        if (mins < 60) return mins ? `${mins}m ago` : 'just now';
        const h = Math.round(mins / 60);
        return h < 48 ? `${h}h ago` : `${Math.round(h / 24)}d ago`;
    }

    function figure(p, caption) {
        const src = webLink(p.figure_large || p.figure);
        if (!src) return '';
        return `<figure class="fig"${p.ratio ? ` style="--r: ${p.ratio.toFixed(3)}"` : ''}><img src="${esc(src)}" alt="Figure from “${esc(plain(p.title))}”"
            loading="eager" decoding="async" referrerpolicy="no-referrer" onerror="this.closest('figure').remove()">${caption ? `<figcaption>${caption}</figcaption>` : ''}</figure>`;
    }

    /** A story's title (already safe to put in the page): the button that opens it, unless it's shown whole. */
    const heading = (title, opens = true) => `<h2 class="story-title">${opens ? `<button type="button" class="story-open" aria-expanded="false">${title}</button>` : title}</h2>`;

    /** A link out, or nothing when there's nowhere safe to go. */
    function away(href, label) {
        const link = webLink(href);
        return link ? `<a href="${esc(link)}" target="_blank" rel="noopener">${esc(label)} <span aria-hidden="true">↗</span></a>` : '';
    }

    /** An issue as it came out: numbered by the day of the year, with its day. */
    function drawEdition() {
        const e = data.edition;
        if (!e) {
            $('folio').textContent = 'The first issue is being set';
            $('edition').innerHTML = '<p class="press-empty">It comes out in the morning, at 8 in Hong Kong.</p>';
        } else {
            $('folio').innerHTML = `<span>No. ${e.number}</span><span>${esc(day(e.id, { weekday: 'short', day: 'numeric', month: 'short' }))}<span class="folio-year"> ${e.id.slice(0, 4)}</span></span>`;
            $('edition').innerHTML = '';
        }
        step('prev', e?.prev);
        step('next', e?.next);
        document.title = e ? `Situation · Dispatch No. ${e.number}` : 'Situation · Dispatch';
    }

    /** The steps to the issue before or after, in the folio, each by its day. */
    function step(dir, id) {
        for (const button of document.querySelectorAll(`.folio-step[data-dir="${dir}"]`)) {
            button.disabled = !id;
            button.dataset.edition = id || '';
            button.querySelector('.folio-step-label').textContent = id ? day(id) : '';
            button.setAttribute('aria-label', id ? `${dir === 'prev' ? 'Previous' : 'Next'} issue, ${day(id)}` : 'No more issues');
        }
    }

    function drawStatus() {
        const fresh = data?.fetched ? ago(data.fetched) : null;
        $('updated').textContent = failure === 'signed-out' ? 'Signed out' : failure ? 'Offline'
            : fresh ? `Updated ${fresh}` : 'Not updated yet';
        const failing = data?.sources?.failing || [];
        $('sourceStatus').classList.toggle('warn', !!failure || failing.length > 0);
        $('sourceStatus').title = failing.length ? `Couldn’t read: ${failing.join(', ')}`
            : data?.sources ? `All ${data.sources.total} sources answered` : '';
        // Said once: with nothing to show, the page itself says it (and the sign-in bar, when there is one).
        let notice = '';
        if (data && failure === 'signed-out') notice = document.querySelector('.signed-out-bar') ? '' : 'Signed out, so this isn’t updating.';
        else if (data && failure) notice = 'Can’t reach the server, so this isn’t updating.';
        else if (failing.length) notice = `Couldn’t read ${failing.join(' or ')} this time.`;
        $('notice').textContent = notice;
        $('notice').hidden = !notice;
    }

    // The issue the page came with (rust/src/server/web/): the first one asked for, when it's that one.
    let given = JSON.parse($('issue').textContent);

    /** Fetch and draw an issue: `push` puts it in the history; `y` puts back where you were. */
    async function load(edition, { push = false, y = null } = {}) {
        try {
            const first = given && (!edition || edition === given.edition?.id) ? given : null;
            given = null;
            const res = first ? null : await fetch(url(`/api/dispatch${edition ? `?edition=${encodeURIComponent(edition)}` : ''}`), { credentials: 'same-origin' });
            if (res?.status === 401) failure = 'signed-out';
            else if (res && !res.ok) throw new Error(res.status);
            else {
                data = first || await res.json();
                failure = null;
                Woodcut.draw($('woodcut'), data.edition?.out);
                drawEdition();
                drawPrint();
                drawPoem();
                drawBird();
                drawForecast();
                drawDates();
                const id = data.edition?.id;
                if (push && id) history.pushState({ edition: id }, '', url(`/dispatch/${id}`));
                else if (edition && fromPath() !== edition) history.replaceState({ edition: id }, '', url(`/dispatch/${edition}`));
                window.scrollTo({ top: push ? 0 : y ?? window.scrollY });
            }
        } catch (_) {
            failure = 'offline';
        }
        if (!data && failure) {
            const why = failure === 'offline' ? 'Can’t reach the server.' : document.querySelector('.signed-out-bar') ? '' : 'Signed out.';
            $('edition').innerHTML = `<p class="press-empty">${why} <button type="button" class="btn retry">Try again</button></p>`;
        }
        drawStatus();
    }

    // ---------- the forecast ----------
    // The day's question about the world (forecast.py), set as a story, shown
    // open since they don't open or shut: the question as a story, with what the newsrooms wrote
    // as its standfirst, your answer beside it, then the results just in. The
    // crowd's odds come from the server only once you've answered, or once it can't be answered.

    const pct = (n) => `${n}%`;
    const on = (iso) => new Date(iso).toLocaleDateString('en-GB', { weekday: 'short', day: 'numeric', month: 'short' });
    const OUTCOME = { yes: 'Yes', no: 'No', void: 'Void: refunded, not scored' };

    /** What the newsrooms Situation reads wrote on it the week before. */
    function reading(news) {
        return news.map((a) => `<div class="standfirst"><p class="standfirst-head"><span class="standfirst-k">${esc(a.outlet)}</span>
            <a href="${esc(webLink(a.url) || '#')}" target="_blank" rel="noopener">${esc(a.title)} <span aria-hidden="true">↗</span></a></p></div>`).join('');
    }

    /** The question as a story: the rule as its abstract, the market as its way out. */
    function asked(q, kicker) {
        const [rule] = (q.rule || '').split(/\n+/);
        return `<article class="story open w8">
            <p class="kicker"><span class="kicker-k">${esc(kicker)}</span><span>${esc(q.subject)}</span><span>Closes ${esc(on(q.closes))}</span></p>
            <h2 class="story-title">${esc(q.title)}</h2>
            ${reading(q.news)}
            ${rule ? `<p class="abstract">${esc(rule)}</p>` : ''}
            <p class="links">${away(q.link, 'Polymarket')}${away(q.source, 'Resolution source')}</p>
        </article>`;
    }

    /** What happened, what you said and what the crowd said, in a sentence. */
    function outcome(q) {
        const scored = q.score ? ` Brier score: you ${q.score.yours.toFixed(2)}, the crowd ${q.score.crowd.toFixed(2)}.` : '';
        const said = q.yours == null ? 'You didn’t answer' : `You said ${pct(q.yours)}`;
        return `${esc(OUTCOME[q.state])}. ${said}; the crowd ${pct(q.crowd)}.${scored}`;
    }

    /** Your answer beside the question: the slider, saved when you let go of it, and greyed out
     * once the question closes. What came of it is news for a later issue, not this one. */
    function answer(q) {
        const set = q.yours != null;
        const live = q.state === 'open';
        // Much the same length whatever it says, a line on a desktop, so the module keeps its size from day to day.
        const by = new Date(q.closes).toLocaleDateString('en-GB', { day: 'numeric', month: 'short' });
        const note = !live ? `Closed; the crowd ${pct(q.crowd)}. Result to follow.`
            : set ? `Saved; the crowd ${pct(q.crowd)}. Change by ${by}.` : `Answer by ${by} to see the crowd’s odds.`;
        return `<div class="story open w4 answer" data-edition="${esc(q.edition)}">
            <p class="kicker"><label class="kicker-k" for="fcChance">Your chance of Yes</label></p>
            <output class="story-title" for="fcChance">${set ? pct(q.yours) : '—'}</output>
            <input class="range${set ? '' : ' unset'}" id="fcChance" type="range" min="0" max="100" step="5" value="${set ? q.yours : 50}"
                style="--v: ${set ? q.yours : 50}%" aria-valuetext="${set ? pct(q.yours) : 'not set'}"${live ? '' : ' disabled'}>
            <div class="range-scale" aria-hidden="true"><span>No</span><span>50</span><span>Yes</span></div>
            <p class="byline" role="status">${note}</p></div>`;
    }

    /** The days from the issue's to a date's first. */
    const off = (d) => Math.round((Date.parse(d.day) - Date.parse(data.edition.id)) / 864e5);

    /** How far off a date is: the beat it's said on (rust/src/dispatch/sections/), in words. */
    function beat(d) {
        const days = off(d);
        if (days > 1) return { 7: 'in a week', 14: 'in two weeks' }[days] || `in ${days} days`;
        return days === 1 ? 'tomorrow' : days === 0 ? 'today' : d.until === data.edition.id ? 'last day' : 'on now';
    }

    /** "Fri 25 Dec", or a span: "25–26 Dec", "30 Nov – 1 Dec". */
    function when(d) {
        if (d.until === d.day) return day(d.day, { weekday: 'short', day: 'numeric', month: 'short' });
        if (d.day.slice(0, 7) === d.until.slice(0, 7)) return `${Number(d.day.slice(8))}–${day(d.until)}`;
        return `${day(d.day)} – ${day(d.until)}`;
    }

    /** What there is to watch of a date, at its hour on your clock, from the day before. */
    function part(p) {
        const state = Date.now() < new Date(p.starts) || !p.ends ? '' : Date.now() < new Date(p.ends) ? ' · Live' : ' · Replay';
        const at = new Date(p.starts).toLocaleString('en-GB', { weekday: 'short', hour: '2-digit', minute: '2-digit' });
        return `<li><span class="date-at">${esc(at)}</span> ${esc(p.name)}${state}</li>`;
    }

    /** The dates coming (rust/src/dispatch/sections/): a holiday, a climbing World Cup, a UFC card, each said two
     * weeks ahead, a week ahead, the day before and while it's on. One row each: the date, then
     * what it is, with where and how far off under it. A section only when there are some. */
    function drawDates() {
        const dates = section('dates') || [];
        const el = $('dates');
        el.hidden = !dates.length;
        el.innerHTML = el.hidden ? '' : `<h2 class="section-head"><span>Dates</span><span class="n">the two weeks ahead</span></h2>
            <ul class="dates">${dates.map((d) => `<li class="date">
                <span class="date-when">${esc(when(d))}</span>
                <div class="date-what">
                    <p class="date-title">${esc(d.title)}</p>
                    <p class="date-meta">${[d.kind, d.place, d.note, beat(d)].filter(Boolean).map(esc).join(' · ')}</p>
                    ${d.parts.length && off(d) <= 1 ? `<ul class="date-parts">${d.parts.map(part).join('')}</ul>` : ''}
                </div></li>`).join('')}</ul>`;
    }

    /** A picture with its text, set as a story, the whole of it beside the text: under its
     * section's head, a kicker (its parts already safe to put in the page), the title, the text and
     * its links, and under the picture who made it, when that's to be said. `shut`, its text is
     * shut, its title the button that opens it to the whole text and the links;
     * the picture stays whole (dispatch.css). */
    function drawPicture(name, head, p, kicker, title, links, { caption = '', shut = false, after = '' } = {}) {
        const el = $(name);
        el.hidden = !p;
        if (!p) { el.innerHTML = ''; return; }
        const [first, ...more] = kicker.filter(Boolean);
        el.innerHTML = `<h2 class="section-head"><span>${head}</span><span class="n">${esc(p.source)}</span></h2>
            <div class="row"><article class="story${shut ? '' : ' open'} w12 side">
                <div class="flow">${figure(p, caption)}<div class="story-head">
                    <p class="kicker"><span class="kicker-k">${first}</span>${more.map((m) => `<span>${m}</span>`).join('')}</p>
                    ${heading(title, shut)}
                </div><p class="abstract">${marked(p.text)}</p>${after}</div>
                ${links ? `<p class="links">${links}</p>` : ''}
            </article></div>`;
    }

    /** The day's print, whole, with what its museum says of it shut until it's opened. */
    function drawPrint() {
        const p = section('print');
        drawPicture('print', 'The day’s print', p, p ? [p.maker, p.date, p.technique].map(esc) : [], p && marked(p.title),
            p && away(p.url, p.source), { shut: true });
    }

    /** The day's bird as the print is, whole, with what Wikipedia says of it shut until it's opened:
     * its Chinese name beside its English, and under its photograph who took it and the licence.
     * Last, the birds it's often taken for, when there are some. */
    function drawBird() {
        const b = section('bird');
        const by = (p) => `<a href="${esc(webLink(p.photo))}" target="_blank" rel="noopener">${p.credit} · ${esc(p.licence)}</a>`;
        const named = (p) => `${marked(p.title)} <span class="bird-zh" lang="zh-HK">${esc(p.zh || '')}</span>`;
        const alike = !b?.alike?.length ? '' : `<div class="alike"><p class="kicker">Often mistaken for</p><ul>${b.alike.map((p) => `<li>
            ${figure(p, by(p))}<a href="${esc(webLink(p.url))}" target="_blank" rel="noopener">${named(p)}</a></li>`).join('')}</ul></div>`;
        drawPicture('bird', 'The day’s bird', b, b ? [esc(b.status), `<i class="latin">${esc(b.latin)}</i>`] : [],
            b && named(b), '', { caption: b && by(b), shut: true, after: alike });
    }

    /** A line of the poem; of a passage, with the words that have a note marked, each a button to it. */
    function line(text, i, notes) {
        const chars = [...text];
        let at = 0;
        const words = notes.map((n, k) => {
            if (n.line !== i) return '';
            const before = chars.slice(at, n.start).join('');
            at = n.end;
            return `${esc(before)}<span class="gloss" role="button" tabindex="0" aria-expanded="false" data-note="${k}">${esc(chars.slice(n.start, n.end).join(''))}</span>`;
        });
        return words.join('') + esc(chars.slice(at).join(''));
    }

    /** The day's poem, to learn by heart: set as a story, line by line, in Hong Kong's characters.
     * Some days it's a passage of 古文觀止 instead, to read with the dictionary's notes on its words. */
    function drawPoem() {
        const p = section('poem');
        const el = $('poem');
        el.hidden = !p;
        // A poem is shown whole, to learn by heart; a passage, long, starts shut.
        const passage = !!p?.notes;
        el.innerHTML = p ? `<h2 class="section-head"><span>The day’s ${passage ? 'passage' : 'poem'}</span><span class="n">${esc(p.book)}</span></h2>
            <div class="row"><article class="story${passage ? '' : ' open'} w12" lang="zh-HK">
                <p class="kicker"><span class="kicker-k">${esc(p.author)}</span><span>${esc(p.form)}</span></p>
                ${heading(esc(p.title), passage)}
                <p class="abstract">${p.lines.map((text, i) => line(text, i, p.notes || [])).join('<br>')}</p>
                ${passage ? `<p class="links">${away('https://dict.revised.moe.edu.tw/', '註釋：教育部《重編國語辭典修訂本》')}</p>` : ''}
            </article></div>` : '';
    }

    /** A marked word, pressed, shows its note under its line: what the dictionary says the word
     * means there. The same word again, or a press anywhere else, puts the note away. */
    function gloss(word) {
        const shown = $('poem').querySelector('.gloss[aria-expanded=true]');
        $('poem').querySelector('.gloss-note')?.remove();
        shown?.setAttribute('aria-expanded', false);
        if (!word || word === shown) return;
        word.setAttribute('aria-expanded', true);
        word.insertAdjacentHTML('afterend', `<span class="gloss-note" role="note">${section('poem').notes[word.dataset.note].senses.map((s) => `<span><b>${esc(s.word)}</b>${s.kind ? `<small>${esc(s.kind)}</small>` : ''}${esc(s.def)}</span>`).join('')}</span>`);
    }
    document.addEventListener('click', (e) => { if (!e.target.closest('.gloss-note')) gloss(e.target.closest('.gloss')); });
    $('poem').addEventListener('keydown', (e) => {
        if (e.key === 'Escape') gloss(null);
        if (e.key !== 'Enter' && e.key !== ' ' || !e.target.matches('.gloss')) return;
        e.preventDefault();
        gloss(e.target);
    });

    function drawForecast() {
        const f = data?.forecast;
        const el = $('forecast');
        el.hidden = !f;
        if (!f) { el.innerHTML = ''; return; }
        const q = f.question;
        // No question: being chosen as the issue comes out, none was eligible, or (an issue from
        // before there were questions) none was ever asked, and then there's nothing to say.
        const none = f.pending ? 'Today’s question is being chosen.'
            : f.asked ? 'No question today: nothing big enough closes in the week ahead.' : '';
        const results = f.results.map((r) => `<div class="row"><article class="story open w12">
            <p class="kicker"><span class="kicker-k">Asked ${esc(day(r.edition))}</span><span>${esc(r.subject)}</span></p>
            <h2 class="story-title">${esc(r.title)}</h2><p class="byline">${outcome(r)}</p></article></div>`).join('');
        if (!q && !none && !results) { el.hidden = true; el.innerHTML = ''; return; }
        el.innerHTML = `<h2 class="section-head"><span>The day’s question</span><span class="n">From Polymarket</span></h2>
            ${q ? `<div class="row asking">${asked(q, 'Forecast')}${answer(q)}</div>` : none ? `<p class="press-empty">${none}</p>` : ''}
            ${results}`;
    }

    // Sliding shows your number; letting go saves it.
    $('forecast').addEventListener('input', (e) => {
        if (!e.target.matches('.range')) return;
        e.target.classList.remove('unset');
        e.target.style.setProperty('--v', pct(e.target.value));
        e.target.setAttribute('aria-valuetext', pct(e.target.value));
        e.target.closest('.answer').querySelector('output').textContent = pct(e.target.value);
    });
    $('forecast').addEventListener('change', async (e) => {
        if (!e.target.matches('.range')) return;
        const box = e.target.closest('.answer');
        const status = box.querySelector('[role=status]');
        status.textContent = 'Saving…';
        try {
            const res = await fetch(url(`/api/forecast/${encodeURIComponent(box.dataset.edition)}`), {
                method: 'POST', credentials: 'same-origin', headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ chance: Number(e.target.value) }),
            });
            const body = await res.json().catch(() => ({}));
            if (!res.ok) throw new Error(body.error || 'Not saved. Let go again to retry.');
            data.forecast = body;
            drawForecast();
        } catch (err) {
            status.textContent = err.message === 'Failed to fetch' ? 'Offline, so not saved. Try again.' : err.message;
        }
    });

    // ---------- reading ----------

    /** A story opens in place to its whole text and the links out;
     * a tap anywhere on it shuts it again (its row grows). Shut from below, it comes back into view. */
    function toggle(el) {
        const open = el.classList.toggle('open');
        el.querySelector('.story-open').setAttribute('aria-expanded', open);
        if (!open && el.getBoundingClientRect().top < 0) el.scrollIntoView({ block: 'start' });
    }

    // A figure opens on its own, over the page, to be zoomed; Back or Close puts it away.
    const viewer = $('viewer');
    let viewing = false;
    let skipPop = false;

    function view(el) {
        const img = el.querySelector('.fig img');
        $('viewerImg').src = img.src;
        $('viewerImg').alt = img.alt;
        $('viewerTitle').textContent = el.querySelector('.story-title').textContent;
        $('viewerStage').classList.remove('zoomed');
        viewer.showModal();
        viewing = true;
        history.pushState({ ...history.state, figure: true }, '');
    }

    viewer.addEventListener('close', () => {
        if (!viewing) return;
        viewing = false;
        skipPop = true;
        history.back();
    });
    $('viewerClose').addEventListener('click', () => viewer.close());
    /** A tap zooms in where it lands, another zooms back out to the whole figure. */
    $('viewerImg').addEventListener('click', (e) => {
        const stage = $('viewerStage');
        const box = e.target.getBoundingClientRect();
        const at = [(e.clientX - box.left) / box.width, (e.clientY - box.top) / box.height];
        stage.classList.toggle('zoomed');
        if (stage.classList.contains('zoomed')) {
            stage.scrollTo(at[0] * stage.scrollWidth - stage.clientWidth / 2, at[1] * stage.scrollHeight - stage.clientHeight / 2);
        }
    });

    /** A press on a story (the print, the bird, a passage) opens or shuts it; on an open one's figure, shows the figure. */
    function read(e) {
        if (e.target.closest('.retry')) return load(fromPath());
        if (e.target.closest('a, .alike, .gloss, .gloss-note') || window.getSelection()?.toString()) return;
        const el = e.target.closest('.story');
        if (!el) return;
        if (e.target.closest('.fig') && el.classList.contains('open')) return view(el);
        if (el.querySelector('.story-open')) toggle(el);   // a poem shown whole doesn't shut
    }
    for (const id of ['edition', 'print', 'poem', 'bird']) $(id).addEventListener('click', read);
    document.addEventListener('click', (e) => {
        const button = e.target.closest('.folio-step');
        if (button?.dataset.edition) load(button.dataset.edition, { push: true });
    });
    // ← and → turn the page.
    document.addEventListener('keydown', (e) => {
        if (viewing || e.altKey || e.ctrlKey || e.metaKey || /input|textarea|select/i.test(e.target.tagName)) return;
        const button = { ArrowLeft: $('prevEdition'), ArrowRight: $('nextEdition') }[e.key];
        if (button && !button.disabled) button.click();
    });

    // The issue is in the address (/dispatch/2026-11-12), so back and forward step through what you
    // read, each where you left it. Leaving for News and coming back soon after does too.
    const fromPath = () => (location.pathname.match(/\/dispatch\/(\d{4}-\d{2}-\d{2})\/?$/) || [])[1] || null;
    const PLACE = 'situation.dispatch.place';
    const SOON = 30 * 60000;
    history.scrollRestoration = 'manual';
    window.addEventListener('popstate', (e) => {
        if (skipPop) { skipPop = false; return; }
        if (viewing) { viewing = false; viewer.close(); return; }
        load(fromPath(), { y: e.state?.y ?? 0 });
    });
    let saving = 0;
    window.addEventListener('scroll', () => {
        clearTimeout(saving);
        saving = setTimeout(() => {
            if (!data?.edition || viewing) return;
            history.replaceState({ ...history.state, edition: data.edition.id, y: window.scrollY }, '');
            try { sessionStorage.setItem(PLACE, JSON.stringify({ edition: data.edition.id, y: window.scrollY, at: Date.now() })); } catch (_) { /* no storage: start at the top */ }
        }, 200);
    }, { passive: true });

    function place() {
        if (fromPath()) return { edition: fromPath(), y: history.state?.y ?? 0 };
        try {
            const saved = JSON.parse(sessionStorage.getItem(PLACE));
            if (saved && Date.now() - saved.at < SOON) return saved;
        } catch (_) { /* no storage */ }
        return { edition: null, y: history.state?.y ?? 0 };
    }

    const start = place();
    load(start.edition, { y: start.y });
    let resizing = 0;
    window.addEventListener('resize', () => {
        clearTimeout(resizing);
        resizing = setTimeout(() => Woodcut.draw($('woodcut'), data?.edition?.out), 150);
    });
    /** Night or day on your clock: at night the figures, drawn on white, are dimmed. */
    const dusk = () => {
        const h = new Date().getHours();
        document.body.classList.toggle('night', h >= NIGHT[0] || h < NIGHT[1]);
    };
    dusk();
    setInterval(() => { drawStatus(); dusk(); }, 60000);
    setInterval(() => !document.hidden && !viewing && load(data?.edition?.id), 30 * 60000);
})();
