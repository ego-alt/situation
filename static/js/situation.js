/* Situation: draw the world, mark today's stories on it, list them beside it. */
(() => {
    const { url, $, esc, webLink, narrow } = App;
    const NS = 'http://www.w3.org/2000/svg';

    const STALE_MS = 30 * 60 * 1000;   // older news than this gets a notice
    const FRESH_MS = 60 * 60 * 1000;   // a place whose story had an article this recently pings on the map
    const HIT_PX = 22;                 // a mark's tap radius on screen (44px across: a fingertip)
    const CLUSTER_PX = 26;             // at world scale, marks closer than this on screen are one
    // Map type, [desktop px, phone px, average letter width in ems]: areas in widely spaced
    // capitals, cities in the news in plain type, reference cities smaller and grey.
    const TYPE = { area: [9, 7.5, 0.84], city: [10.5, 9, 0.56], ref: [9, 7.5, 0.55] };
    const DOT_PX = 3;                  // close up, a city in the news: its dot's radius on screen
    /** A kind of map type's size on screen: bigger on a big map (a monitor, read from across the room), up to half again. */
    const typeSize = (kind) => TYPE[kind][narrow.matches ? 1 : 0] * Math.min(1.5, Math.max(1, (world ? screen().r.width : 0) / 1000));

    let world = null;
    let data = null;
    // What you saw last time, on this device: {story id: its headline}. A story you
    // haven't seen is new, one whose headline has moved on since is updated. The
    // marks hold for the visit; leaving the page (or opening the story) clears them.
    const SEEN_KEY = 'situation.seen';
    const store = (k, v) => { try { if (v === undefined) return JSON.parse(localStorage.getItem(k)); localStorage.setItem(k, JSON.stringify(v)); } catch (_) { return null; } };
    let before = store(SEEN_KEY);       // null: the first visit, when nothing is marked
    let openId = null;
    let filter = null;                 // { label, isos?: Set, ids?: Set, country?: iso } when the list shows one place
    let failure = null;                // 'offline' | 'signed-out' while refreshes fail
    // While a headline is open and the map went to it, where the map was before;
    // null once the user moves the map themselves (then closing leaves it be).
    let following = null;

    function el(tag, attrs = {}, parent) {
        const node = document.createElementNS(NS, tag);
        for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
        if (parent) parent.appendChild(node);
        return node;
    }

    function ago(iso) {
        if (!iso) return '';
        const mins = Math.max(0, Math.round((Date.now() - new Date(iso)) / 60000));
        if (mins < 60) return `${mins}m`;
        const h = Math.round(mins / 60);
        return h < 48 ? `${h}h` : `${Math.round(h / 24)}d`;
    }

    const clockTime = (iso) => new Date(iso).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false });

    // ---------- map ----------
    //
    // The view is a viewBox in map units (the world is world.width across). Pinch, scroll,
    // drag, double-tap and the buttons move it. Closer than DETAIL_W, each country in view
    // loads its regions and biggest cities, and stories show as the places they name.

    const DETAIL_W = 260;              // closer than this: regions, cities, places in the news
    const LABEL_W = 30;                // closer still: region names
    const STORY_W = 60;                // an opened story's places are shown at least this wide: in their country, with its neighbours
    const MIN_W = 6;                   // the closest zoom (a few hundred km across)
    let view = null;                   // the user's { x, y, w, h }; null = the automatic view
    let frame = null;                  // the view being drawn: labels stay inside it
    const details = new Map();         // iso → the country's region file once loaded
    const loading = new Set();
    const boxes = new Map();           // iso → [x0, y0, x1, y1] of its outline on the world map
    let drawing = false;

    function drawMap() {
        const svg = $('map');
        svg.setAttribute('preserveAspectRatio', 'xMidYMid meet');
        svg.innerHTML = '';
        // The hatching the jamming is drawn with (its spacing set as the map zooms, in drawLive).
        const defs = el('defs', {}, svg);
        const hatch = el('pattern', { id: 'hatch', patternUnits: 'userSpaceOnUse', width: 4, height: 4, patternTransform: 'rotate(45)' }, defs);
        el('line', { x1: 0, y1: 0, x2: 0, y2: 4, class: 'hatch-line' }, hatch);
        // Everything on the map is in one group, shown again a world to each side when the
        // view crosses the date line, so the map goes round (see wrap()).
        const all = el('g', { id: 'world' }, svg);
        el('path', { d: world.outline, class: 'sphere' }, all);
        el('path', { d: graticule(), class: 'graticule' }, all);
        const land = el('g', { id: 'land' }, all);
        for (const c of world.countries) {
            const p = el('path', { d: c.d, class: 'land', 'data-iso': c.iso }, land);
            const t = el('title', {}, p);
            t.textContent = c.name;
        }
        // The live layers sit under the news: what's behind (areas) over the land, what's in front (points) under the marks.
        for (const id of ['detail', 'live-back', 'refs', 'track', 'live-front', 'signals', 'marks']) el('g', { id }, all);
    }

    // ---------- going round ----------
    //
    // The map has no edge east or west: the view's centre is kept on the world itself (x in
    // 0..width), and where the view runs past either side a copy of the world, made as it's
    // drawn, shows there (a real copy: an SVG <use> copy isn't reached by the page's styles).
    // Whatever asks what's in view asks of the view and of it a world to either side.

    /** The same view with its centre on the world (the one the map draws from). */
    function wrapped(v) {
        if (v.w >= world.width) return { ...v, x: 0 };
        const W = world.width;
        const centre = (((v.x + v.w / 2) % W) + W) % W;
        return { ...v, x: centre - v.w / 2 };
    }

    /** Whether a box [x0, y0, x1, y1] is in the view, on the world or a copy of it. */
    function inView(b, v) {
        if (!b || !(b[1] < v.y + v.h && b[3] > v.y)) return false;
        return [0, world.width, -world.width].some((dx) => b[0] + dx < v.x + v.w && b[2] + dx > v.x);
    }

    /** Copies of the world where the view runs past its edges, made once it's drawn. */
    function wrap(v) {
        const svg = $('map');
        svg.querySelectorAll(':scope > g.wrap').forEach((g) => g.remove());
        for (const dx of [-world.width, world.width]) {
            if (!(dx < 0 ? v.x < 0 : v.x + v.w > world.width)) continue;
            const copy = $('world').cloneNode(true);
            copy.removeAttribute('id');
            copy.querySelectorAll('[id]').forEach((n) => n.removeAttribute('id'));
            copy.setAttribute('class', 'wrap');
            copy.setAttribute('transform', `translate(${dx} 0)`);
            copy.setAttribute('aria-hidden', 'true');
            svg.appendChild(copy);
        }
    }

    /** A click on a copy of the world, sent to what's under it on the world itself. */
    function clickThrough(e) {
        let [x, y] = toMap(e.clientX, e.clientY);
        x = ((x % world.width) + world.width) % world.width;
        const point = $('map').createSVGPoint();             // an SVGPoint: Brave takes no DOMPoint here
        point.x = x;
        point.y = y;
        const hit = [...document.querySelectorAll('#marks .news-mark .hit, #signals .signal-mark .hit')]
            .find((c) => Math.hypot(x - c.cx.baseVal.value, y - c.cy.baseVal.value) <= c.r.baseVal.value)
            || [...document.querySelectorAll('#land .land')].find((p) => p.isPointInFill?.(point));
        hit?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    }

    // The map is Patterson's cylindrical projection (rust/src/geo/projection.rs): x is the longitude,
    // y a polynomial in the latitude, cut at 84°N and 60°S.
    const TOP_LAT = 84, BOTTOM_LAT = -60;
    const pattersonY = (phi) => 1.0148 * phi + 0.23185 * phi ** 5 - 0.14499 * phi ** 7 + 0.02406 * phi ** 9;
    const projX = (lon) => ((lon + 180) / 360) * world.width;
    const projY = (lat) => (pattersonY(TOP_LAT * Math.PI / 180) - pattersonY(Math.min(TOP_LAT, Math.max(BOTTOM_LAT, lat)) * Math.PI / 180)) * (world.width / (2 * Math.PI));

    /** Lines of latitude and longitude every 30°, and the equator. */
    function graticule() {
        const lines = [];
        for (let lon = -150; lon <= 150; lon += 30) lines.push(`M${projX(lon)},0V${world.height}`);
        for (const lat of [60, 30, 0, -30]) lines.push(`M0,${projY(lat).toFixed(1)}H${world.width}`);
        return lines.join('');
    }

    function box(iso) {
        if (!boxes.has(iso)) {
            const p = document.querySelector(`#land .land[data-iso="${iso}"]`);
            if (!p) return null;
            const b = p.getBBox();
            boxes.set(iso, [b.x, b.y, b.x + b.width, b.y + b.height]);
        }
        return boxes.get(iso);
    }

    /** The map's size on screen, and its shape: measured once at the start of each frame,
     * before anything changes, and kept for the rest of it. Measuring while the map is being
     * redrawn makes the browser lay the page out again, which was most of what a frame cost. */
    let mapSize = null;
    function measure() {
        const panel = $('map').parentElement;   // its layout size: the map itself may be scaled while it moves
        mapSize = { width: panel.clientWidth, height: panel.clientHeight };
    }
    function screen() {
        if (!mapSize) measure();
        return { r: mapSize, aspect: mapSize.width ? mapSize.height / mapSize.width : world.height / world.width };
    }
    /** Where the map's panel is on screen now (it scrolls on a phone), for pointer positions:
     * the panel's, since the map itself is drawn past its edges and moved while it moves. */
    function mapBox() {
        const r = $('map').parentElement.getBoundingClientRect();
        const { width, height } = screen().r;
        return { left: r.left, top: r.top, width, height };
    }

    // On a phone the map is drawn past the panel's edges, half its width each side and a
    // quarter of its height above and below, so a drag shows map already drawn, not an empty
    // strip until it's drawn again: a thumb's drag is much of a small map, and a small map is
    // cheap to draw. Not on a desktop: on a laptop's graphics even 15% more around a big map
    // made zooming and opening stories stutter (12 Dec 2026). Labels, and close up the regions,
    // stay inside the panel's view.
    const over = () => (narrow.matches ? [0.5, 0.25] : [0, 0]);
    function overscan(v) {
        const [ox, oy] = over();
        return { x: v.x - ox * v.w, y: v.y - oy * v.h, w: v.w * (1 + 2 * ox), h: v.h * (1 + 2 * oy) };
    }
    /** The map's place over its panel, for the margin it's drawn with; turned about the panel's corner. */
    function placeMap() {
        const [ox, oy] = over();
        const m = $('map').style;
        [m.left, m.top, m.width, m.height] = [`${-ox * 100}%`, `${-oy * 100}%`, `${(1 + 2 * ox) * 100}%`, `${(1 + 2 * oy) * 100}%`];
        m.transformOrigin = `${(ox / (1 + 2 * ox)) * 100}% ${(oy / (1 + 2 * oy)) * 100}%`;
    }

    /** The map filling its panel: the world cropped to the panel's shape (no empty
     * bands), over the stretch of it with the most news (a FLASH country counts
     * three times). Zooming out shows the rest, up to the whole world. */
    function autoView() {
        const { aspect } = screen();
        const W = world.width;
        const H = world.height;
        const places = data ? countries() : [];
        const w = Math.min(W, H / aspect);
        const h = w * aspect;
        const weight = (c) => (c.kind === 'flash' ? 3 : 1);
        // Each place in turn at the view's left, a tenth in: the stretch taking in the most news
        // wins, and the view centres on the places in it.
        let x = (W - w) / 2;
        let best = 0;
        for (const left of places.map((c) => c.top.x - w * 0.1)) {
            const inside = places.filter((c) => c.top.x >= left + w * 0.05 && c.top.x <= left + w * 0.95);
            const score = inside.reduce((n, c) => n + weight(c), 0);
            if (score > best) {
                best = score;
                x = (Math.min(...inside.map((c) => c.top.x)) + Math.max(...inside.map((c) => c.top.x))) / 2 - w / 2;
            }
        }
        const shown = places.filter((c) => c.top.x >= x && c.top.x <= x + w).map((c) => c.top.y);
        const cy = shown.length ? (Math.min(...shown) + Math.max(...shown)) / 2 : H * 0.42;   // land sits north of the middle
        return { x: Math.min(Math.max(x, 0), W - w), y: h > H ? (H - h) / 2 : Math.min(Math.max(cy - h / 2, 0), H - h), w, h };
    }

    const current = () => view || autoView();

    /** The view showing a box, with a margin, no closer than `minW` across. */
    function fit([x0, y0, x1, y1], minW = 14) {
        const { aspect } = screen();
        let w = Math.max((x1 - x0) * 1.5, ((y1 - y0) * 1.5) / aspect, minW);
        w = Math.min(w, world.width);
        const h = w * aspect;
        return clamp({ x: (x0 + x1) / 2 - w / 2, y: (y0 + y1) / 2 - h / 2, w, h });
    }

    function clamp(v) {
        const { aspect } = screen();
        const w = Math.min(Math.max(v.w, MIN_W), world.width);
        const h = w * aspect;
        // Zoomed out past the world's height, it sits in the middle of the panel.
        const x = wrapped({ ...v, w }).x;   // east and west it goes round
        const y = h >= world.height ? (world.height - h) / 2 : Math.min(Math.max(v.y, -h * 0.25), world.height - h * 0.75);
        return { x, y, w, h };
    }

    let tween = 0;                     // the running animation; a newer view cancels it

    let goal = null;                   // where the map is headed (the view, once any animation ends)

    // While the map moves (dragged, pinched, scrolled, or animating to a place), what's drawn
    // isn't drawn again each frame: the browser moves and scales it as a picture, which costs
    // nothing, and it's drawn properly once the motion stops. Redrawing every frame meant
    // painting tens of thousands of points each time, which no browser does at 60 frames a second.
    const SETTLE_MS = 120;             // still this long, the map is drawn properly
    let drawn = null;                  // the view the map was last drawn at
    let settling = 0, moving = false;

    /** Show the current view by moving what's drawn; draw it properly once it's still. */
    function move() {
        clearTimeout(settling);
        settling = setTimeout(render, SETTLE_MS);
        if (moving) return;
        moving = true;
        requestAnimationFrame(() => {
            moving = false;
            if (!drawn) return render();
            // the view's copy nearest what's drawn: across the date line it jumps a world
            let v = current();
            if (v.w < world.width) v = { ...v, x: v.x + world.width * Math.round((drawn.x - v.x) / world.width) };
            const { width, height } = screen().r;
            const k = drawn.w / v.w;
            $('map').style.transform = `translate(${((drawn.x - v.x) / v.w) * width}px, ${((drawn.y - v.y) / v.h) * height}px) scale(${k})`;
        });
    }

    function setView(v, animate = false) {
        const to = v && clamp(v);
        goal = to;
        const mine = ++tween;
        if (!animate || window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
            view = to;
            return animate ? render() : move();
        }
        const from = current();
        let end = to || autoView();
        // the short way round: the copy of the place nearest where the map is
        if (end.w < world.width) end = { ...end, x: end.x + world.width * Math.round((from.x - end.x) / world.width) };
        const t0 = performance.now();
        const step = (t) => {
            if (mine !== tween) return;
            const k = Math.min(1, Math.max(0, (t - t0) / 350));   // a frame's time can precede t0
            const e = 1 - (1 - k) ** 3;
            view = { x: from.x + (end.x - from.x) * e, y: from.y + (end.y - from.y) * e,
                w: from.w + (end.w - from.w) * e, h: from.h + (end.h - from.h) * e };
            if (k < 1) { move(); requestAnimationFrame(step); }
            else { view = to; render(); }
        };
        requestAnimationFrame(step);
    }

    function zoomAt(mx, my, factor) {
        const v = current();
        const w = Math.min(Math.max(v.w / factor, MIN_W), world.width);
        const h = w * (v.h / v.w);
        setView({ x: mx - (mx - v.x) * (w / v.w), y: my - (my - v.y) * (h / v.h), w, h });
    }

    function toMap(clientX, clientY) {
        const v = current();
        const r = mapBox();
        return [v.x + ((clientX - r.left) / r.width) * v.w, v.y + ((clientY - r.top) / r.height) * v.h];
    }

    function render() {
        if (drawing || !world) return;
        drawing = true;
        requestAnimationFrame(() => {
            drawing = false;
            measure();
            clearTimeout(settling);
            const v = current();
            placeMap();
            const all = overscan(v);                              // what's drawn, past the panel's edges
            frame = v;
            drawn = v;
            $('map').setAttribute('viewBox', `${all.x} ${all.y} ${all.w} ${all.h}`);
            $('map').style.transform = '';
            const upp = v.w / (screen().r.width || 1);            // map units per screen pixel
            const close = v.w < DETAIL_W;
            const theatre = document.querySelector('.theatre');
            theatre.classList.toggle('zoomed', !!view);
            theatre.classList.toggle('close', close);
            const over = overlays(upp);                           // measured before the map changes
            drawDetail(v, close);
            drawLive(v, upp);
            // The news first, then the week's places, then cities for orientation: each gives way to the last.
            const taken = drawMarks(upp, close, over);
            drawSignals(upp, taken);
            drawLegend();
            drawTrack(upp, taken);
            drawRefs(v, upp, close, taken);
            wrap(all);                                            // last: the copies copy all of it
        });
    }


    async function loadDetail(iso) {
        if (details.has(iso) || loading.has(iso)) return details.get(iso);
        loading.add(iso);
        try {
            const res = await fetch(url(`/static/map/regions/${iso}.json`));
            if (res.ok) details.set(iso, await res.json());
        } catch (_) { /* the world map still shows */ }
        loading.delete(iso);
        render();
        return details.get(iso);
    }

    /** A country's detailed outline and regions on the map, built once (null until its file loads). */
    function detailGroup(iso) {
        const layer = $('detail');
        const d = details.get(iso);
        if (!layer || !d) return null;
        let g = layer.querySelector(`g[data-iso="${iso}"]`);
        if (!g) {
            g = el('g', { 'data-iso': iso }, layer);
            el('path', { d: d.outline, class: 'land detail-land', 'data-iso': iso }, g);
            const regions = el('g', { class: 'regions' }, g);
            for (const r of d.regions) {
                const p = el('path', { d: r.d, class: 'region', 'data-name': r.name }, regions);
                el('title', {}, p).textContent = r.name;
            }
        }
        return g;
    }

    /** Detailed outlines and regions for the countries in view, built once each. */
    function drawDetail(v, close) {
        const layer = $('detail');
        const shown = new Set();
        if (close) {
            for (const c of world.countries) {
                if (!inView(box(c.iso), v)) continue;
                const d = details.get(c.iso);
                if (!d) { loadDetail(c.iso); continue; }
                shown.add(c.iso);
                detailGroup(c.iso);
            }
        }
        const key = [...shown].sort().join();
        if (key === drawDetail.shown && layer.childElementCount === drawDetail.groups) return;
        drawDetail.shown = key;
        drawDetail.groups = layer.childElementCount;
        layer.querySelectorAll(':scope > g').forEach((g) => { g.style.display = shown.has(g.dataset.iso) ? '' : 'none'; });
        document.querySelectorAll('#land .land').forEach((p) => p.classList.toggle('covered', shown.has(p.dataset.iso)));
    }

    /** Reference cities, and region names when close, for orientation. */
    function drawRefs(v, upp, close, taken = []) {
        const layer = $('refs');
        layer.innerHTML = '';
        if (!close) return;
        // Fewer, bigger cities the further out: enough to know where you are, and only
        // in the countries in the news (the rest of the map stays quiet).
        const minPop = v.w < 15 ? 100000 : v.w < 60 ? 500000 : v.w < 120 ? 1000000 : 3000000;
        const hot = new Set(data ? countries().map((c) => c.iso) : []);
        const named = new Set([...document.querySelectorAll('#marks .tag')].map((t) => t.textContent.toLowerCase()));
        const within = (x, y) => inView([x, y, x, y], v);
        // Places the news or the week's track already name.
        const onMap = new Set([...document.querySelectorAll('#marks .tag, #track .track-label')].map((t) => t.textContent));
        for (const [iso, d] of details) {
            if (!inView(d.bbox, v) || (hot.size && !hot.has(iso))) continue;
            for (const c of d.cities) {
                if (c.pop < minPop || !within(c.x, c.y) || onMap.has(c.name)) continue;
                if (taken.some(([tx, ty, tw, th]) => c.x >= tx && c.x <= tx + tw && c.y >= ty && c.y <= ty + th)) continue;
                const spot = labelSpot(c.x, c.y, c.name, taken, upp, 3, false, 'ref');
                if (!spot) continue;                              // no room for its name: no dot either
                el('circle', { cx: c.x, cy: c.y, r: 1.6 * upp, class: 'city' }, layer);
                const t = el('text', { x: spot.x, y: spot.y, class: 'city-label', 'text-anchor': spot.anchor, 'data-iso': iso }, layer);
                t.style.fontSize = `${typeSize('ref') * upp}px`;
                t.textContent = c.name;
            }
        }
        if (v.w >= LABEL_W) return;
        // Region names after the cities, wherever they fit.
        for (const [iso, d] of details) {
            if (!inView(d.bbox, v) || (hot.size && !hot.has(iso))) continue;
            for (const r of d.labels) {
                if (!within(r.x, r.y) || named.has(r.name.toLowerCase())) continue;   // a region in the news is named already
                const w = r.name.length * 6 * upp;
                const h = 9 * upp;
                const at = [r.x - w / 2, r.y - h / 2, w, h];
                if (taken.some(([tx, ty, tw, th]) => at[0] < tx + tw && tx < at[0] + w && at[1] < ty + th && ty < at[1] + h)) continue;
                taken.push(at);
                const t = el('text', { x: r.x, y: r.y + h * 0.35, class: 'region-label', 'text-anchor': 'middle' }, layer);
                t.style.fontSize = `${8.5 * upp}px`;
                t.textContent = r.name;
            }
        }
    }

    /** The past week of a war in the country picked: every place its reports name there,
     * bigger the more often, fading with age. */
    function drawTrack(upp, taken = []) {
        const layer = $('track');
        layer.innerHTML = '';
        const track = filter?.country ? [...new Map(data.ongoing.flatMap((w) => w.track).filter((t) => t.iso === filter.country).map((t) => [t.name, t])).values()] : [];
        if (!track.length) return;
        const now = Date.now();
        const named = new Set(data.stories.flatMap((s) => (s.spots || []).map((p) => p.name)));
        for (const t of track) {
            const r = (3 + Math.sqrt(t.n) * 2.2) * upp;
            taken.push([t.x - r, t.y - r, 2 * r, 2 * r]);
        }
        for (const [i, t] of track.entries()) {
            const hours = (now - new Date(t.last)) / 3600000;
            const fresh = Math.max(0.25, 1 - hours / 168);
            const r = (3 + Math.sqrt(t.n) * 2.2) * upp;
            const g = el('g', { class: 'track-spot' }, layer);
            el('circle', { cx: t.x, cy: t.y, r, 'fill-opacity': 0.35 * fresh, 'stroke-opacity': fresh }, g);
            el('title', {}, g).textContent = `${t.name}: named in ${t.n} article${t.n > 1 ? 's' : ''} this week, last ${ago(t.last)} ago`;
            if (i < 8 && !named.has(t.name)) {                  // today's mark already says its name
                const spot = labelSpot(t.x, t.y, t.name, taken, upp, r / upp + 3);
                if (spot) {
                    const label = el('text', { x: spot.x, y: spot.y, class: 'track-label', 'text-anchor': spot.anchor }, g);
                    label.style.fontSize = `${10 * upp}px`;
                    label.textContent = t.name;
                }
            }
        }
    }

    const onMap = () => data.stories.filter((s) => ['flash', 'priority'].includes(s.tier));
    const highest = (stories) => (stories.some((s) => s.tier === 'flash') ? 'flash' : 'priority');

    /** Today's stories grouped by country, biggest first: one mark each. */
    function countries(stories = onMap()) {
        const byIso = new Map();
        for (const s of stories) {
            if (s.x == null || !s.iso) continue;
            if (!byIso.has(s.iso)) byIso.set(s.iso, []);
            byIso.get(s.iso).push(s);
        }
        return [...byIso.entries()].map(([iso, stories]) => ({
            iso, stories, x: stories[0].x, y: stories[0].y, top: stories[0], place: stories[0].place || iso,
            kind: highest(stories),
            label: `${countryName(iso)}${stories.length > 1 ? ` +${stories.length - 1}` : ''}`,
        }));
    }

    /** Close up: the places today's stories name, each with its stories; stories that
     * name no place inside a country keep their country's mark. */
    function places() {
        const byPlace = new Map();
        const unplaced = [];
        for (const s of onMap()) {
            if (!s.spots?.length) { unplaced.push(s); continue; }
            for (const p of s.spots) {
                const key = `${p.name}|${p.iso}`;
                if (!byPlace.has(key)) byPlace.set(key, { ...p, stories: [] });
                byPlace.get(key).stories.push(s);
            }
        }
        const spots = [...byPlace.values()].map((p) => ({
            ...p, place: p.name, label: p.name, top: p.stories[0], where: p.kind,   // city or region
            kind: highest(p.stories),
        }));
        const placed = new Set(spots.map((p) => p.iso));
        return [...spots, ...countries(unplaced).filter((c) => !placed.has(c.iso))];
    }

    // A region the news names, as its outline on the zoomed map ({ path, box }): the
    // outline that holds the region's point (names differ between the gazetteer and the map).
    const areas = new Map();
    function areaFor(m) {
        if ((m.where || m.kind) !== 'region') return null;
        const key = `${m.name}|${m.iso}`;
        if (areas.has(key)) return areas.get(key);
        const g = detailGroup(m.iso);
        if (!g) return null;                                 // not loaded yet: ask again next time
        const hidden = g.style.display === 'none';
        g.style.display = '';                                // laid out, to measure
        const point = $('map').createSVGPoint();             // not a DOMPoint: Brave takes only an SVGPoint here
        point.x = m.x;
        point.y = m.y;
        const path = [...g.querySelectorAll('.region')].find((p) => p.isPointInFill?.(point));
        const b = path?.getBBox();
        if (hidden) g.style.display = 'none';
        if (!path) return null;                              // maybe not laid out yet: ask again next time
        const found = { path, box: [b.x, b.y, b.x + b.width, b.y + b.height] };
        areas.set(key, found);
        return found;
    }

    /** Today's stories on the map; returns the room their dots and labels take.
     * Close up, a region in the news is tinted as an area and a city is a dot. */
    // The outlines tinted or picked last time: only these are cleared before tinting again
    // (clearing every country and region took longer than the rest of a frame).
    const lit = new Set();
    function light(p, ...classes) {
        p.classList.add(...classes);
        lit.add(p);
    }

    function drawMarks(upp, close, over = []) {
        const layer = $('marks');
        if (!layer || !data) return [];
        layer.innerHTML = '';
        for (const p of lit) p.classList.remove('hot-flash', 'hot-priority', 'selected');
        lit.clear();
        for (const c of countries()) {
            document.querySelectorAll(`.land[data-iso="${c.iso}"]`).forEach((p) => light(p, `hot-${c.kind}`));
        }
        // The country picked on the map, in the news or not, is lit (and drawn last, so its whole edge shows).
        if (filter?.country) {
            document.querySelectorAll(`.land[data-iso="${filter.country}"]`).forEach((p) => {
                light(p, 'selected');
                p.parentNode.appendChild(p);
            });
        }
        const marks = close ? places() : cluster(countries(), upp);
        // A country in the news is tinted and named on itself in spaced capitals, as is a region
        // close up; a city (which has no outline to tint) is a small dot with its name beside it.
        const dotted = (m) => close && !!m.where && !areaFor(m);
        const style = (m) => (dotted(m) ? 'city' : 'area');
        const dot = DOT_PX * upp;
        const taken = [...over, ...marks.filter(dotted).map((m) => [m.x - dot, m.y - dot, 2 * dot, 2 * dot])];
        const spots = marks.map((m) => labelSpot(m.x, m.y, m.label, taken, upp, dotted(m) ? DOT_PX + 4 : 0, !dotted(m), style(m)));
        for (const [i, m] of [...marks.entries()].reverse()) {     // biggest drawn last, on top
            const ids = m.stories.map((s) => s.id);
            const picked = filter && (filter.ids ? ids.some((id) => filter.ids.has(id)) : filter.isos?.has(m.iso));
            const selected = picked || ids.includes(openId) ? ' selected' : '';
            const area = close ? areaFor(m) : null;
            if (area) {
                light(area.path, `hot-${m.kind}`, ...(selected ? ['selected'] : []));
                area.path.parentNode.appendChild(area.path);   // drawn last: its neighbours' borders don't cover half its edge
            }
            // picked or opened: the country itself is outlined
            if (selected && !close) (m.isos || [m.iso]).forEach((iso) => document.querySelectorAll(`.land[data-iso="${iso}"]`).forEach((p) => light(p, 'selected')));
            const g = el('g', {
                class: `news-mark ${m.kind}${selected}`, 'data-iso': m.iso, tabindex: 0, role: 'button',
                'aria-label': `${m.place}: ${m.stories.length} ${m.stories.length > 1 ? 'stories' : 'story'}`,
            }, layer);
            el('circle', { cx: m.x, cy: m.y, r: HIT_PX * upp, class: 'hit' }, g);
            // A new article in the last hour: the place pings.
            if (m.stories.some((st) => Date.now() - new Date(st.newest) < FRESH_MS)) el('circle', { cx: m.x, cy: m.y, r: 18 * upp, class: 'ping' }, g);
            if (dotted(m)) el('circle', { cx: m.x, cy: m.y, r: dot, class: 'core' }, g);
            el('title', {}, g).textContent = m.stories.map((s) => s.headline).join('\n');
            const spot = spots[i];
            if (spot) {
                const tag = el('text', { x: spot.x, y: spot.y, class: `tag ${m.kind} ${style(m)}`, 'text-anchor': spot.anchor }, g);
                tag.style.fontSize = `${typeSize(style(m)) * upp}px`;
                tag.textContent = m.label;
            }
            const pick = () => {
                if (m.name) return showStories(m.name, ids);
                if (m.isos) { showPlace(m.place, m.isos); return zoomTo(m.isos); }   // a group: zoom to them all
                return showPlace(m.place, [m.iso], { zoom: m.iso });
            };
            g.addEventListener('click', (e) => { if (!dragged) pick(); e.stopPropagation(); });
            g.addEventListener('keydown', (e) => {
                if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); pick(); }
            });
            g.addEventListener('mouseenter', () => highlight(m.iso, true));
            g.addEventListener('mouseleave', () => highlight(m.iso, false));
        }
        return taken;
    }

    /** At world scale, marks that would touch are one: the biggest story's country
     * leads it ("UA +4"), the list shows them all, and a tap zooms to them. */
    function cluster(marks, upp) {
        const out = [];
        for (const m of marks) {                             // biggest first
            const near = out.find((c) => Math.hypot(c.x - m.x, c.y - m.y) < CLUSTER_PX * upp);
            if (!near) { out.push({ ...m, stories: [...m.stories], members: [m] }); continue; }
            near.members.push(m);
            near.stories.push(...m.stories);
            if (m.kind === 'flash') near.kind = 'flash';
        }
        for (const c of out.filter((g) => g.members.length > 1)) {
            c.isos = c.members.map((m) => m.iso);
            c.label = `${countryName(c.iso)} +${c.members.length - 1}`;
            c.place = c.members.map((m) => m.place).join(', ');
        }
        return out;
    }

    /** Where a label goes: right of its point, else left, above or below, wherever
     * it doesn't cover a label already placed; none if all are taken. */
    function labelSpot(x, y, text, taken, upp, gapPx = 9, centred = false, kind = 'area') {
        const [size, width] = [typeSize(kind), TYPE[kind][2]];
        const w = text.length * size * width * upp;
        const h = size * 1.15 * upp;
        const gap = gapPx * upp;
        const options = [
            ...(centred ? [{ x, y: y + h * 0.35, anchor: 'middle', box: [x - w / 2, y - h / 2] }] : []),   // on the place itself
            { x: x + gap, y: y + h * 0.35, anchor: 'start', box: [x + gap, y - h / 2] },
            { x: x - gap, y: y + h * 0.35, anchor: 'end', box: [x - gap - w, y - h / 2] },
            { x, y: y - gap, anchor: 'middle', box: [x - w / 2, y - gap - h] },
            { x, y: y + gap + h * 0.8, anchor: 'middle', box: [x - w / 2, y + gap] },
        ];
        // clear of every label placed, by a few pixels: labels that only touch read as one
        const m = 3 * upp;
        const clear = ([bx, by]) => !taken.some(([tx, ty, tw, th]) => bx < tx + tw + m && tx < bx + w + m && by < ty + th + m && ty < by + h + m);
        // inside the map, clear of its edges, if any side allows it (Greenland's label goes below, not off the top)
        const pad = 4 * upp;
        const inside = ([bx, by]) => !frame || (bx >= frame.x + pad && by >= frame.y + pad
            && bx + w <= frame.x + frame.w - pad && by + h <= frame.y + frame.h - pad);
        const spot = options.find((o) => clear(o.box) && inside(o.box)) || options.find((o) => clear(o.box));
        if (spot) taken.push([...spot.box, w, h]);
        return spot || null;
    }

    /** The map's buttons and legend, in map units: labels keep out from under them. */
    function overlays(upp) {
        const r = mapBox();
        if (!frame || !r.width) return [];
        return [...document.querySelectorAll('.theatre .zoom .btn, .theatre .legend, .theatre .layers')]
            .map((n) => n.getBoundingClientRect())
            .filter((b) => b.width && b.height)
            .map((b) => [frame.x + (b.left - r.left - 4) * upp, frame.y + (b.top - r.top - 4) * upp, (b.width + 8) * upp, (b.height + 8) * upp]);
    }

    function highlight(iso, on) {
        document.querySelectorAll(`.news-mark[data-iso="${iso}"], .item[data-iso="${iso}"]`).forEach((n) => n.classList.toggle('active', on));
    }

    /** Zoom to countries' mainlands (not their far-off islands and territories): a story's
     * places are framed within their whole country, never a province alone. */
    async function zoomTo(isos, still = () => true) {
        const go = (bs) => setView(fit([Math.min(...bs.map((b) => b[0])), Math.min(...bs.map((b) => b[1])),
            Math.max(...bs.map((b) => b[2])), Math.max(...bs.map((b) => b[3]))]), true);
        const outlines = isos.map(box).filter(Boolean);
        if (outlines.length) go(outlines);                    // there at once, on the world map's outline...
        const d = await Promise.all(isos.map(loadDetail));
        const bs = d.map((x, i) => x?.focus || box(isos[i])).filter(Boolean);
        if (bs.length && still()) go(bs);                     // ...then on the mainland, once its detail is in
    }

    // Gestures: drag to pan, pinch or scroll to zoom, double-tap to zoom in.
    const pointers = new Map();
    let dragged = false;
    let gesture = null;

    function startGestures() {
        const svg = $('map');
        svg.addEventListener('wheel', (e) => {
            e.preventDefault();
            following = null;
            const [mx, my] = toMap(e.clientX, e.clientY);
            zoomAt(mx, my, Math.exp(-e.deltaY * (e.ctrlKey ? 0.01 : 0.0015)));
        }, { passive: false });
        svg.addEventListener('dblclick', (e) => {
            following = null;
            const [mx, my] = toMap(e.clientX, e.clientY);
            zoomAt(mx, my, 2);
        });
        // Tapping a country (not a pin) shows its card and its stories, and goes to
        // it unless the map is already close.
        svg.addEventListener('click', (e) => {
            if (dragged) return;
            if (e.target.closest('g.wrap')) return clickThrough(e);
            if (e.target.closest('.news-mark')) return;
            const land = e.target.closest('[data-iso]');
            const c = land && world.countries.find((x) => x.iso === land.dataset.iso);
            if (!c) return;
            showPlace(c.name, [c.iso], { zoom: current().w < DETAIL_W ? null : c.iso });
        });
        svg.addEventListener('pointerdown', (e) => {
            pointers.set(e.pointerId, [e.clientX, e.clientY]);
            dragged = false;
            gesture = { start: [e.clientX, e.clientY], view: current(), pts: new Map(pointers) };
        });
        window.addEventListener('pointermove', (e) => {
            if (!pointers.has(e.pointerId) || !gesture) return;
            pointers.set(e.pointerId, [e.clientX, e.clientY]);
            const { r } = screen();
            const v0 = gesture.view;
            if (pointers.size === 1) {
                const dx = e.clientX - gesture.start[0];
                const dy = e.clientY - gesture.start[1];
                if (!dragged && Math.hypot(dx, dy) < 5) return;
                dragged = true;
                following = null;
                setView({ ...v0, x: v0.x - (dx / r.width) * v0.w, y: v0.y - (dy / r.height) * v0.h });
            } else if (pointers.size === 2) {
                const [a, b] = [...pointers.values()];
                const [a0, b0] = [...gesture.pts.values()].length === 2 ? [...gesture.pts.values()] : [a, b];
                if (gesture.pts.size !== 2) gesture.pts = new Map(pointers);
                dragged = true;
                following = null;
                const d0 = Math.hypot(a0[0] - b0[0], a0[1] - b0[1]) || 1;
                const factor = Math.hypot(a[0] - b[0], a[1] - b[1]) / d0;
                const box = mapBox();
                const mid0 = [(a0[0] + b0[0]) / 2 - box.left, (a0[1] + b0[1]) / 2 - box.top];
                const mid = [(a[0] + b[0]) / 2 - box.left, (a[1] + b[1]) / 2 - box.top];
                const w = Math.min(Math.max(v0.w / factor, MIN_W), world.width);
                const h = w * (v0.h / v0.w);
                // The map point under the fingers' first midpoint stays under their midpoint now.
                const mx = v0.x + (mid0[0] / r.width) * v0.w;
                const my = v0.y + (mid0[1] / r.height) * v0.h;
                setView({ x: mx - (mid[0] / r.width) * w, y: my - (mid[1] / r.height) * h, w, h });
            }
        });
        const end = (e) => {
            pointers.delete(e.pointerId);
            gesture = pointers.size ? { start: [...pointers.values()][0], view: current(), pts: new Map(pointers) } : null;
        };
        window.addEventListener('pointerup', end);
        window.addEventListener('pointercancel', end);
        document.querySelector('.zoom').addEventListener('click', (e) => {
            const b = e.target.closest('button');
            if (!b) return;
            const v = current();
            following = null;                                    // the map is the user's now
            if (b.dataset.zoom === 'world') return setView(null, true);
            zoomAt(v.x + v.w / 2, v.y + v.h / 2, b.dataset.zoom === 'in' ? 2 : 0.5);
        });
    }

    // ---------- intel panel ----------

    /** "2h ago", with the full local date and time on hover. */
    const FULL = new Intl.DateTimeFormat([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', hour12: false });
    function stamp(iso, prefix = '') {
        if (!iso) return '';
        const full = FULL.format(new Date(iso));
        const rel = ago(iso) === '0m' ? 'just now' : `${ago(iso)} ago`;
        return `<time datetime="${esc(iso)}" title="${esc(prefix ? `${prefix} ${full}` : full)}">${prefix ? `${prefix.toLowerCase()} ` : ''}${rel}</time>`;
    }

    /** "14:02 local": when the latest report came, on the clocks where it happens;
     * left out where the clocks read the same as yours. */
    // A clock's formatter for each time zone ('' for yours), made once: making one is slow, using it isn't.
    const clocks = new Map();
    function clockIn(zone) {
        if (!clocks.has(zone)) clocks.set(zone, new Intl.DateTimeFormat([], { hour: '2-digit', minute: '2-digit', hour12: false, ...(zone ? { timeZone: zone } : {}) }));
        return clocks.get(zone);
    }
    function localTime(iso, zone) {
        if (!iso || !zone) return '';
        try {
            const there = clockIn(zone).format(new Date(iso));
            if (there === clockIn('').format(new Date(iso))) return '';
            return `<span class="local" title="The latest report, in local time there (${esc(zone.replace(/_/g, ' '))})">${there} local</span>`;
        } catch (_) {
            return '';
        }
    }

    /** A country's everyday English name ("United States", not "United States of America"). */
    const regionNames = (() => { try { return new Intl.DisplayNames(['en'], { type: 'region' }); } catch (_) { return null; } })();
    function countryName(iso, fallback = iso) {
        try { return regionNames?.of(iso) || fallback; } catch (_) { return fallback; }
    }

    /** The box round a country's biggest piece of land (the US without Alaska and the
     * Aleutians, which cross the date line), from its map path. */
    function mainland(d) {
        let best = null;
        for (const part of d.split('M').slice(1)) {
            const n = part.match(/-?[\d.]+/g)?.map(Number) || [];
            const xs = n.filter((_, i) => i % 2 === 0);
            const ys = n.filter((_, i) => i % 2 === 1);
            const b = [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
            if (!best || (b[2] - b[0]) * (b[3] - b[1]) > (best[2] - best[0]) * (best[3] - best[1])) best = b;
        }
        return best;
    }

    /** The lead story's locator: its country, tinted, among its neighbours. */
    function locatorHtml(s, kind) {
        const shape = world?.countries.find((c) => c.iso === s.iso);
        const b = shape && mainland(shape.d);
        if (!b) return '';
        const pad = Math.max(b[2] - b[0], b[3] - b[1], 24) * 0.6;
        const v = [b[0] - pad, b[1] - pad, b[2] - b[0] + 2 * pad, b[3] - b[1] + 2 * pad];
        const side = Math.max(v[2], v[3]);
        const [x, y] = [v[0] - (side - v[2]) / 2, v[1] - (side - v[3]) / 2];
        const near = world.countries.filter((c) => {
            const o = box(c.iso);
            return o && o[0] < x + side && o[2] > x && o[1] < y + side && o[3] > y;
        });
        const paths = near.map((c) => `<path d="${c.d}" class="${c.iso === s.iso ? `here ${kind}` : ''}"/>`).join('');
        return `<svg class="locator" viewBox="${x} ${y} ${side} ${side}" aria-hidden="true">${paths}</svg>`;
    }

    /** When each outlet reported, over the last day: a mark for each on a line that ends now. */
    function dayHtml(s) {
        const marks = s.sources.map((a) => 1 - (Date.now() - new Date(a.published)) / 864e5).filter((at) => at >= 0)
            .map((at) => `<rect x="${(Math.min(at, 1) * 95).toFixed(1)}%" y="2" width="4" height="4"/>`).join('');
        return `<svg class="day" aria-hidden="true"><title>When each outlet reported, over the last 24 hours</title><line x2="100%" y1="4" y2="4"/>${marks}</svg>`;
    }

    const IMPACT = { flash: 'Grave, and just happened', priority: 'Reaches well beyond where it happened', routine: 'Stays with one place or company' };

    function itemHtml(s, place) {
        if (s.id === hiding) {
            return `<div class="item undo" data-undo="${s.id}">Hidden from your list.
                <button type="button" class="btn btn-ghost undo-button">Undo</button></div>`;
        }
        const fresh = before && !(s.id in before) ? 'New' : before && before[s.id] !== s.headline ? 'Updated' : '';
        const lang = s.tier === 'local' ? ' lang="zh-HK"' : '';
        // The top story has a small map of where it is.
        const lead = !filter && place === 0 && s.tier !== 'local';
        // Kept for when it's opened: the time there, and Wikipedia's notice.
        const signal = (data.signals || []).find((g) => g.story_id === s.id);
        const facts = [localTime(s.newest, s.zone), s.itn ? '<span>In Wikipedia\'s In the news</span>' : '',
            signal?.lead ? `<span>${esc(signal.source)} saw it ${signal.lead < 90 ? `${signal.lead} min` : `${Math.round(signal.lead / 60)}h`} before the first report</span>` : ''].filter(Boolean);
        return `
            <article class="item ${s.impact}${lead ? ' lead' : ''}${openId === s.id ? ' open' : ''}" data-id="${s.id}" data-iso="${esc(s.iso || '')}" tabindex="0">
                <div class="meta">
                    <span class="impact ${s.impact}" title="${IMPACT[s.impact]}"></span>
                    ${s.breaking ? '<span class="breaking" title="Several outlets picked it up in the last 3 hours">Breaking</span>' : ''}
                    ${s.running ? '<span class="live" title="A running story: events that are part of one thing, or follow one another">Live</span>' : ''}
                    ${fresh ? `<span class="fresh" title="Since your last visit">${fresh}</span>` : ''}
                    ${s.iso && s.tier !== 'local' ? `<span class="where" title="${esc(s.place)}">${esc(countryName(s.iso, s.place))}</span>` : ''}
                    <span class="sep">${ago(s.newest)}</span>
                    <span class="sep">${s.outlets} outlet${s.outlets === 1 ? '' : 's'}${s.joined && s.joined < s.outlets ? ` <span class="joined" title="Joined in the last 3 hours">+${s.joined}</span>` : ''}</span>
                    ${dayHtml(s)}
                </div>
                ${lead ? locatorHtml(s, s.tier) : ''}
                <h3 class="headline"${lang}>${esc(s.headline)}</h3>
                ${facts.length ? `<p class="facts">${facts.join('<span aria-hidden="true"> · </span>')}</p>` : ''}
                ${s.opening ? `<p class="opening"${lang}>${esc(s.opening)}</p>` : s.also ? `<p class="also"${lang}><span class="also-tag">${esc(s.also.outlet)} · ${esc(ago(s.also.at))}</span> ${esc(s.also.title)}</p>` : ''}
                ${s.running ? developmentsHtml(s) : sourcesHtml(s.sources)}
            </article>`;
    }

    /** Each outlet's headline and link, shown once the story is open. */
    function sourcesHtml(sources) {
        const rows = sources.map((a) => {
            const link = webLink(a.url);
            const title = esc(a.title);
            const times = [stamp(a.published), stamp(a.updated, 'Updated')].filter(Boolean).join(' · ');
            return `<li><span class="outlet">${esc(a.outlet)}${times ? ` · ${times}` : ''}</span>${link ? `<a href="${esc(link)}" target="_blank" rel="noopener">${title}</a>` : title}</li>`;
        }).join('');
        return `<ul class="sources">${rows}</ul>`;
    }

    /** A running story's developments, the newest first: three at a glance (not the one
     * it's named for), and once it's open every one, each with its own outlets. */
    function developmentsHtml(s) {
        let glance = 0;
        const rows = (s.developments || []).map((d) => {
            const more = d.headline === s.headline || glance++ >= 3;
            return `<li${more ? ' class="more"' : ''}><p class="development"><span class="n">${d.outlets} src</span>${esc(d.headline)}</p>${sourcesHtml(d.sources)}</li>`;
        }).join('');
        const rest = s.events - (s.developments || []).length;
        return rows ? `<ol class="developments">${rows}</ol>${rest > 0 ? `<p class="developments-rest">and ${rest} earlier ${rest === 1 ? 'report' : 'reports'}</p>` : ''}` : '';
    }

    const FOLDED_KEY = 'situation.folded';
    const folded = new Set(store(FOLDED_KEY) || []);

    /** A section of the list under its bar, which folds it away. */
    function section(name, count, rows, colour = '') {
        if (!count) return '';
        const open = !folded.has(name);
        return `<button type="button" class="section-head ${colour}" data-section="${name}" aria-expanded="${open}"><span>${name}</span><span class="n">${count}</span></button>
            ${open ? rows : ''}`;
    }

    function fold(head) {
        const name = head.dataset.section;
        if (!folded.delete(name)) {
            folded.add(name);
            // Scrolled into it: back to its top first, so the next section isn't pulled past.
            const past = head.getBoundingClientRect().bottom - head.nextElementSibling.getBoundingClientRect().top;
            if (past > 0) for (const el of [window, document.querySelector('.intel')]) el.scrollBy(0, -past);
        }
        store(FOLDED_KEY, [...folded]);
        drawFeed();
        document.querySelector(`[data-section="${name}"]`).focus({ preventScroll: true });
    }

    // ---------- signals: disaster alerts and strong earthquakes (rust/src/ingest/signals.rs) ----------

    // ---------- the live layers (rust/src/ingest/live/) ----------
    //
    // Sirens, internet outages, GPS jamming and military aircraft, each a layer on the map
    // that S, O, J and A (or its row in the panel) turn on and off; the choice is kept here.
    // /api/live is asked every 30 seconds; the jamming, a day's map, when its day changes.

    const LAYERS_KEY = 'situation.layers';
    const LAYER_KEYS = { s: 'sirens', o: 'outages', j: 'jamming', a: 'aircraft' };
    const layersOn = { sirens: true, outages: true, jamming: true, aircraft: true, ...(store(LAYERS_KEY) || {}) };
    const LIVE_MS = 30 * 1000;
    const FRESH_ALERT_MS = 15 * 60 * 1000;   // a region's alert this new breathes
    const RING_MS = 10 * 60 * 1000;          // a siren this recent pings
    const SIREN_MS = 60 * 60 * 1000;         // and fades out over the hour
    const NOTABLE = new Set(['surveillance', 'tanker', 'bomber']);
    const ROLE = { surveillance: 'surveillance', tanker: 'tanker', bomber: 'bomber', transport: 'transport', fighter: 'fighter', helicopter: 'helicopter', other: 'military' };
    // A plane, nose up, about two units across: scaled to a few pixels and turned to its heading.
    // An aircraft: a chevron, nose up, about two units across, turned to its heading.
    const PLANE = 'M0,-1L0.72,0.8L0,0.38L-0.72,0.8Z';
    let live = null, liveText = '', jamPaths = null, jamDay = null, jamHigh = 0;

    async function loadLive() {
        try {
            const res = await fetch(url('/api/live'), { credentials: 'same-origin' });
            if (!res.ok) throw new Error(String(res.status));
            const text = await res.text();
            $('layers').classList.remove('stale');
            if (text === liveText) return drawLayersPanel();
            liveText = text;
            live = JSON.parse(text);
            if (live.jam_day && live.jam_day !== jamDay) loadJamming(live.jam_day);
            if (live.ukraine.length && !details.has('UA')) loadDetail('UA');   // its regions' outlines
            drawLayersPanel();
            render();
        } catch (_) {
            $('layers').classList.add('stale');
        }
    }

    /** The day's jamming, as two paths (strong and moderate): drawn as two shapes, not 1,400. */
    async function loadJamming(day) {
        try {
            const res = await fetch(url('/api/live/jamming'), { credentials: 'same-origin' });
            if (!res.ok) return;
            const jam = await res.json();
            const paths = { high: [], medium: [] };
            for (const c of jam.cells) paths[c.level]?.push(`M${c.points.map((pt) => pt.join(',')).join('L')}Z`);
            jamPaths = { high: paths.high.join(''), medium: paths.medium.join('') };
            jamHigh = paths.high.length;
            jamDay = day;
            drawLayersPanel();
            render();
        } catch (_) { /* the other layers still show */ }
    }

    function drawLayersPanel() {
        if (!live) return;
        const counts = {
            sirens: live.ukraine.filter((a) => !a.standing).length + new Set(live.sirens.map((x) => x.name)).size,
            outages: live.outages.length,
            jamming: jamPaths ? jamHigh : null,
            aircraft: live.aircraft.length,
        };
        const failing = { sirens: ['sirens', 'ukraine'], outages: ['outages'], jamming: ['jamming'], aircraft: ['aircraft'] };
        for (const b of document.querySelectorAll('#layers .layer')) {
            const name = b.dataset.layer;
            const n = counts[name];
            const cell = b.querySelector('.layer-n');
            cell.textContent = n == null ? '–' : String(n);
            cell.classList.toggle('zero', n === 0);
            b.setAttribute('aria-pressed', String(layersOn[name]));
            b.classList.toggle('failing', failing[name].some((k) => live.status?.[k]?.error));
        }
        const times = Object.values(live.status || {}).map((x) => x.at).filter(Boolean).map((t) => new Date(t));
        $('liveAt').textContent = times.length ? clockIn('').format(new Date(Math.max(...times))) : '';
    }

    function toggleLayer(name) {
        layersOn[name] = !layersOn[name];
        store(LAYERS_KEY, layersOn);
        drawLayersPanel();
        render();
    }

    // Kyiv the city and Kyiv the region are both "Kyiv" on the map: the city is the smaller.
    const uaRegions = new Map();
    function uaRegion(name) {
        const ua = details.get('UA');
        if (!ua) return null;
        if (uaRegions.has(name)) return uaRegions.get(name);
        const size = (d) => {
            const n = d.match(/-?\d+(?:\.\d+)?/g).map(Number);
            const xs = n.filter((_, i) => i % 2 === 0), ys = n.filter((_, i) => i % 2 === 1);
            return (Math.max(...xs) - Math.min(...xs)) * (Math.max(...ys) - Math.min(...ys));
        };
        let found;
        if (name === 'Kyiv city' || name === 'Kyiv region') {
            const kyivs = ua.regions.filter((r) => r.name === 'Kyiv').sort((a, b) => size(a.d) - size(b.d));
            found = name === 'Kyiv city' ? kyivs[0] : kyivs[kyivs.length - 1];
        } else found = ua.regions.find((r) => r.name === name);
        uaRegions.set(name, found || null);
        return found || null;
    }

    function drawLive(v, upp) {
        const back = $('live-back'), front = $('live-front');
        if (!back) return;
        back.innerHTML = '';
        front.innerHTML = '';
        if (!live || narrow.matches) return;
        // the hatching's lines a few pixels apart and a pixel wide, at any zoom
        const hatch = $('hatch');
        for (const a of ['width', 'height']) hatch.setAttribute(a, 4 * upp);
        hatch.querySelector('line').setAttribute('y2', 4 * upp);
        const now = Date.now();
        const tag = (layer, x, y, text, cls) => {
            const t = el('text', { x, y, class: cls, 'text-anchor': 'middle' }, layer);
            t.style.fontSize = `${typeSize('area') * upp}px`;
            t.textContent = text;
        };
        // Moderate jamming only close up: across the world it's a scatter of noise.
        if (layersOn.jamming && jamPaths) {
            for (const level of v.w < 400 ? ['medium', 'high'] : ['high']) if (jamPaths[level]) el('path', { d: jamPaths[level], class: `jam ${level}` }, back);
        }
        if (layersOn.outages) {
            for (const o of live.outages) {
                const land = document.querySelector(`#land .land[data-iso="${o.iso}"]`);
                const b = box(o.iso);
                if (!land || !b) continue;
                const g = el('g', {}, back);
                el('path', { d: land.getAttribute('d'), class: 'outage' }, g);
                el('title', {}, g).textContent = `${o.name}: internet ${Math.round(o.drop * 100)}% below normal since ${clockIn('').format(new Date(o.since))}`;
                tag(back, (b[0] + b[2]) / 2, b[3] + 12 * upp, `OFFLINE −${Math.round(o.drop * 100)}%`, 'outage-tag');
            }
        }
        if (layersOn.sirens) {
            for (const a of live.ukraine) {
                const r = uaRegion(a.region);
                if (!r) continue;
                const fresh = a.since && now - new Date(a.since) < FRESH_ALERT_MS;
                const g = el('g', {}, back);
                el('path', { d: r.d, class: `alert-region${a.standing ? ' standing' : ''}${fresh ? ' fresh' : ''}` }, g);
                el('title', {}, g).textContent = `${a.region}: air-raid alert${a.since ? ` since ${clockIn('').format(new Date(a.since))}` : ''}`;
            }
            const recent = live.sirens.filter((x) => now - new Date(x.at) < SIREN_MS);
            for (const x of recent) {
                const age = now - new Date(x.at);
                const g = el('g', { opacity: Math.max(0.3, 1 - age / SIREN_MS).toFixed(2) }, front);
                el('circle', { cx: x.xy[0], cy: x.xy[1], r: 3 * upp, class: 'siren' }, g);
                if (age < RING_MS) el('circle', { cx: x.xy[0], cy: x.xy[1], r: 7 * upp, class: 'siren-ring' }, g);
                el('title', {}, g).textContent = `${x.name}: ${x.kind}, ${ago(x.at)} ago`;
            }
            if (recent.length) {
                const ys = recent.map((x) => x.xy[1]);
                tag(front, recent.reduce((n, x) => n + x.xy[0], 0) / recent.length, Math.min(...ys) - 12 * upp, `SIRENS · ${new Set(recent.map((x) => x.name)).size}`, 'siren-tag');
            }
        }
        if (layersOn.aircraft) {
            const close = v.w < 200;
            for (const pl of live.aircraft) {
                const notable = NOTABLE.has(pl.role);
                const k = (notable ? 5 : 3.8) * upp;
                const g = el('g', {}, front);
                el('path', { d: PLANE, class: `plane${notable ? ' notable' : ''}`,
                    transform: `translate(${pl.xy[0]} ${pl.xy[1]}) rotate(${pl.heading || 0}) scale(${k})` }, g);
                const bits = [pl.call || pl.id.toUpperCase(), `${pl.type || '?'} ${ROLE[pl.role] || 'military'}`,
                    pl.alt ? `${Math.round(pl.alt / 100) * 100} ft` : '', pl.speed ? `${pl.speed} kt` : ''];
                el('title', {}, g).textContent = bits.filter(Boolean).join(' · ');
                if (close && notable && pl.call) {
                    const t = el('text', { x: pl.xy[0] + 9 * upp, y: pl.xy[1] + 3 * upp, class: 'plane-tag' }, front);
                    t.style.fontSize = `${typeSize('ref') * upp}px`;
                    t.textContent = pl.call;
                }
            }
        }
    }

    /** The live layers are for a desktop's map: a phone's is too small, so none are shown or read there. */
    function startLive() {
        if (narrow.matches) return;
        $('layers').addEventListener('click', (e) => {
            const b = e.target.closest('.layer');
            if (b) toggleLayer(b.dataset.layer);
        });
        document.addEventListener('keydown', (e) => {
            if (e.metaKey || e.ctrlKey || e.altKey || e.target.closest('input, textarea, select, [contenteditable]')) return;
            const name = LAYER_KEYS[e.key.toLowerCase()];
            if (name) toggleLayer(name);
        });
        document.addEventListener('visibilitychange', () => { if (!document.hidden) loadLive(); });
        setInterval(() => !document.hidden && loadLive(), LIVE_MS);
        loadLive();
    }

    const KIND = { EQ: 'Earthquake', TC: 'Cyclone', VO: 'Eruption', FL: 'Flood' };
    const shortDay = (iso) => new Date(iso).toLocaleDateString('en-GB', { day: 'numeric', month: 'short' });

    /** When: an earthquake's or eruption's moment; a cyclone's or flood's span. */
    function signalWhen(g) {
        if (g.kind === 'EQ' || g.kind === 'VO') return `${ago(g.started)} ago`;
        return new Date(g.ended) > Date.now() ? `since ${shortDay(g.started)}` : `${shortDay(g.started)}–${shortDay(g.ended)}`;
    }

    function signalsHtml(list) {
        const rows = list.map((g) => {
            const story = g.story_id != null && data.stories.find((s) => s.id === g.story_id);
            const news = story ? `<p class="signal-news">In the news: <span>${esc(story.headline)}</span></p>` : '';
            const lead = g.lead ? `<span class="sep">seen ${g.lead < 90 ? `${g.lead} min` : `${Math.round(g.lead / 60)}h`} before the news</span>` : '';
            return `<article class="item signal ${g.level}" data-signal="${esc(g.id)}" tabindex="0" role="button">
                <div class="meta">
                    <span class="kind">${KIND[g.kind]}</span>
                    ${g.iso ? `<span class="where">${esc(countryName(g.iso, g.place || g.iso))}</span>` : ''}
                    <span class="sep">${signalWhen(g)}</span>
                    <span class="sep">${esc(g.source)} ${g.level}</span>
                    ${lead}
                </div>
                <h3 class="headline">${esc(g.title)}</h3>
                ${g.place && g.place !== countryName(g.iso || '', '') ? `<p class="facts-line">${esc(g.place)}</p>` : ''}
                ${news}
                ${g.url ? `<p class="signal-link"><a href="${esc(g.url)}" target="_blank" rel="noopener">${esc(g.source)} report</a></p>` : ''}
            </article>`;
        }).join('');
        return section('Signals', list.length, rows, 'signal');
    }

    /** The legend names only what's on the map: no signal swatch on a day without signals. */
    function drawLegend() {
        const shown = new Set(data ? countries().map((c) => c.kind) : []);
        if (data?.signals?.length) shown.add('signal');
        const legend = document.querySelector('.theatre .legend');
        legend.querySelectorAll('[data-kind]').forEach((n) => { n.hidden = !shown.has(n.dataset.kind); });
        legend.hidden = !shown.size;
    }

    /** Signals on the map: a thin double ring where it is, its short name beside it, quieter than the news. */
    function drawSignals(upp, taken = []) {
        const layer = $('signals');
        if (!layer) return;
        layer.innerHTML = '';
        for (const g of data?.signals || []) {
            const node = el('g', { class: `signal-mark ${g.level}`, 'data-signal': g.id, role: 'button', tabindex: 0,
                'aria-label': `${g.title}${g.place ? `, ${g.place}` : ''}` }, layer);
            el('circle', { cx: g.x, cy: g.y, r: HIT_PX * upp, class: 'hit' }, node);
            el('circle', { cx: g.x, cy: g.y, r: 3 * upp, class: 'ring' }, node);
            el('circle', { cx: g.x, cy: g.y, r: 7 * upp, class: 'ring outer' }, node);
            el('title', {}, node).textContent = `${g.title}${g.place ? ` · ${g.place}` : ''}`;
            const name = g.kind === 'EQ' && g.magnitude ? `M${g.magnitude.toFixed(1)}` : g.title.replace(/^Cyclone /, '').replace(/ eruption$/, '');
            const spot = labelSpot(g.x, g.y, name, taken, upp, 11);
            if (spot) {
                const t = el('text', { x: spot.x, y: spot.y, class: 'tag area signal-tag', 'text-anchor': spot.anchor }, node);
                t.style.fontSize = `${typeSize('area') * upp}px`;
                t.textContent = name;
            }
            node.addEventListener('click', (e) => { if (!dragged) showSignal(g.id); e.stopPropagation(); });
        }
    }

    /** A signal picked, on the map or in the list: the map goes to it, and its story opens if the news has one. */
    function showSignal(id) {
        const g = data.signals.find((x) => x.id === id);
        if (!g) return;
        setView(fit([g.x, g.y, g.x, g.y], STORY_W), true);
        if (g.story_id != null && data.stories.some((s) => s.id === g.story_id)) toggle(g.story_id, g.story_id);
        else document.querySelector(`.item[data-signal="${CSS.escape(id)}"]`)?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
    }

    // ---------- a country's card ----------

    const cards = new Map();           // iso → the card, or a promise of it

    function loadCard(iso) {
        if (cards.has(iso)) return;
        cards.set(iso, fetch(url(`/api/country/${iso}`), { credentials: 'same-origin' })
            .then((r) => (r.ok ? r.json() : null)).catch(() => null)
            .then((card) => {
                cards.set(iso, card);
                if (filter?.country === iso) drawFeed();
            }));
    }

    function cardHtml(iso) {
        const card = cards.get(iso);
        if (!card || card instanceof Promise) return '';
        const now = card.zone ? new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false, timeZone: card.zone }) : '';
        const languages = (card.languages || []).map((code) => named('language', code)).filter(Boolean);
        const wars = data.ongoing.filter((w) => w.isos.includes(iso)).map((w) => w.topic);
        const facts = [
            card.capital && ['Capital', esc(card.capital)],
            card.leader && ['Leader', esc(card.leader)],
            now && ['Local time', `${now} <span class="muted">${esc(card.zone.split('/').pop().replace(/_/g, ' '))}</span>`],
            (card.population || card.area) && ['Size', [card.population && `${compact.format(card.population)} people`,
                card.area && `${compact.format(card.area)} km²`].filter(Boolean).join(' · ')],
            languages.length && ['Language', esc(languages.join(', '))],
            wars.length && ['Ongoing', wars.map(esc).join('<br>')],
            ['In the news', card.last
                ? `${card.stories_30d} in 30 days · last ${ago(card.last.at)} ago`
                : 'Nothing in 30 days'],
        ].filter(Boolean);
        return `<div class="country-card"><div class="country-head">${card.flag ? `<img class="flag" src="${url(`/static/flags/${card.iso}.svg`)}" alt="">` : ''}
                <div><div class="country-name">${esc(card.name)}</div>${card.region ? `<div class="country-region">${esc(card.region)}</div>` : ''}</div></div>
            <dl>${facts.map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`).join('')}</dl></div>`;
    }

    const compact = new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 });

    /** A language's name from its code, in English ("yue" → "Cantonese"). */
    function named(type, code) {
        try {
            const name = new Intl.DisplayNames(['en'], { type }).of(code);
            return name && name !== code ? name : null;
        } catch (_) { return null; }
    }


    let lastShown = null;   // what the list showed last: a change fades it in

    const SEPARATE_KEY = 'situation.separate';
    let separate = store(SEPARATE_KEY) === true;   // running stories shown as their developments, each on its own

    /** The switch between running stories and their developments on their own, when there's one. */
    function arrangeHtml(stories) {
        if (!stories.some((s) => s.running)) return '';
        const option = (on, label) => `<button type="button" class="arrange-option" data-separate="${on}" aria-pressed="${separate === on}">${label}</button>`;
        return `<div class="arrange" role="group" aria-label="How running stories show">${option(false, 'Grouped')}${option(true, 'Separate')}</div>`;
    }

    function drawFeed() {
        const inPlace = (s) => !filter || (filter.ids ? filter.ids.has(s.id) : filter.isos.has(s.iso));
        const listed = data.stories.filter(inPlace);
        const stories = separate ? listed.flatMap((s) => (s.running ? s.developments || [] : [s])) : listed;
        let html = arrangeHtml(listed);
        if (filter) {
            html += `<div class="filter"><span>Showing <b>${esc(filter.label)}</b></span>
                <button type="button" class="btn filter-clear">Show all</button></div>`;
            if (filter.country) html += cardHtml(filter.country);
        }
        const abroad = stories.filter((s) => s.tier !== 'local');
        const local = stories.filter((s) => s.tier === 'local');
        html += section('World', abroad.length, abroad.map(itemHtml).join(''));
        html += section('Hong Kong', local.length, local.map(itemHtml).join(''));
        if (!stories.length) {
            html += filter
                ? '<div class="empty">Nothing here today.</div>'
                : '<div class="empty">Quiet. Nothing in the last 24 hours.</div>';
        }
        html += signalsHtml((data.signals || []).filter((g) => !filter || (!filter.ids && filter.isos.has(g.iso))));
        const shown = filter ? filter.label : '';
        if (shown !== lastShown) {
            $('feed').classList.remove('swap');
            void $('feed').offsetWidth;                          // restart the fade
            $('feed').classList.add('swap');
            lastShown = shown;
        }
        $('feed').innerHTML = html;
        render();
    }

    let syncing = false;

    function drawStatus() {
        const fresh = data?.fetched ? ago(data.fetched) : null;
        $('sync').textContent = syncing ? 'Updating…' : failure === 'signed-out' ? 'Signed out'
            : failure ? 'Offline' : fresh ? (fresh === '0m' ? 'Updated just now' : `Updated ${fresh} ago`) : 'Not updated yet';
        const silent = data?.sources?.silent || [];
        const stale = data && (!data.fetched || Date.now() - new Date(data.fetched) > STALE_MS);
        $('syncButton').classList.toggle('warn', !!failure || stale || silent.length > 0);
        $('syncButton').title = [
            silent.length ? `Quiet for 6 hours or more: ${silent.join(', ')}` : data?.sources ? `All ${data.sources.total} feeds answering` : '',
            'Tap to fetch the news now',
        ].filter(Boolean).join('. ');
        // Say plainly when what's on screen isn't current.
        let notice = '';
        const from = data?.fetched ? ` News from ${clockTime(data.fetched)}.` : '';
        if (failure === 'signed-out') notice = `Signed out, so this isn't updating.${from}`;
        else if (failure) notice = `Can't reach the server, so this isn't updating.${from}`;
        else if (stale) {
            notice = data.fetched ? `No new news since ${clockTime(data.fetched)}: fetching seems stuck.` : 'No news fetched yet.';
        }
        $('notice').textContent = notice;
        $('notice').hidden = !notice;
    }

    /** Open or close a headline. Opening one takes the map to it and closing it takes
     * the map back; the list stays as it is. */
    function toggle(id, open) {
        openId = open ?? openId !== id ? id : null;
        document.querySelectorAll('.item[data-id]').forEach((n) => n.classList.toggle('open', Number(n.dataset.id) === openId));
        const story = openId != null && data.stories.flatMap((s) => [s, ...(s.developments || [])]).find((s) => s.id === openId);
        if (story && before) {                                   // read now: not new any more
            before[story.id] = story.headline;
            document.querySelector(`.item[data-id="${story.id}"] .fresh`)?.remove();
        }
        if (story) {
            following ??= { view: goal };                        // keep the first view, across several headlines
            showOnMap(story);
        } else if (following) {
            setView(following.view, true);
            following = null;
        } else {
            render();
        }
    }

    /** The places a story names in its country, or else the country itself. It goes there at
     * once, and takes in the regions' whole outlines when the country's detail has loaded. */
    async function showOnMap(story) {
        const here = (story.spots || []).filter((p) => p.iso === story.iso);
        const still = () => openId === story.id;              // not closed or changed while loading
        if (here.length) {
            const go = () => {
                // A region's whole outline, a city's point.
                const boxes = here.map((p) => {
                    const area = areaFor(p);
                    return area ? area.box : [p.x, p.y, p.x, p.y];
                });
                setView(fit([Math.min(...boxes.map((b) => b[0])), Math.min(...boxes.map((b) => b[1])),
                    Math.max(...boxes.map((b) => b[2])), Math.max(...boxes.map((b) => b[3]))], STORY_W), true);
            };
            go();
            if (here.some((p) => p.kind === 'region' && !areaFor(p))) {
                await loadDetail(story.iso);
                if (still()) go();
            }
        } else if (story.iso) {
            // too small for the world map's outlines (Hong Kong, the Vatican): its point first
            if (!box(story.iso) && story.x != null) setView(fit([story.x, story.y, story.x, story.y], STORY_W), true);
            zoomTo([story.iso], still);
        }
    }

    function showPlace(label, isos, { zoom = null } = {}) {
        const country = isos.length === 1 ? isos[0] : null;
        if (country) loadCard(country);
        filter = { label, isos: new Set(isos), country };
        following = null;
        showFiltered();
        if (zoom) zoomTo([zoom]);
    }

    function showStories(label, ids) {
        filter = { label, ids: new Set(ids) };
        showFiltered();
    }

    function showFiltered() {
        drawFeed();
        const intel = document.querySelector('.intel');
        if (narrow.matches) {
            // The map stays on top: bring the list's start up to just under it, if it's scrolled past.
            const map = document.querySelector('.theatre');
            const start = intel.getBoundingClientRect().top + window.scrollY - map.offsetHeight - (parseFloat(getComputedStyle(map).top) || 0);
            if (window.scrollY > start) window.scrollTo({ top: start, behavior: 'smooth' });
        }
        else intel.scrollTop = 0;
    }

    /** Back to everything: the whole list, and the whole world. */
    function clearFilter() {
        filter = null;
        following = null;
        drawFeed();
        setView(null, true);
    }

    $('feed').addEventListener('click', (e) => {
        const head = e.target.closest('.section-head');
        if (head) { fold(head); return; }
        if (e.target.closest('a')) return;
        if (e.target.closest('.filter-clear')) return clearFilter();
        const arrange = e.target.closest('.arrange-option');
        if (arrange) {
            separate = arrange.dataset.separate === 'true';
            store(SEPARATE_KEY, separate);
            return drawFeed();
        }
        if (e.target.closest('.retry')) return refresh();
        const undo = e.target.closest('.undo-button');
        if (undo) return restore(Number(undo.closest('[data-undo]').dataset.undo));
        const signal = e.target.closest('.item[data-signal]');
        if (signal) return showSignal(signal.dataset.signal);
        const item = e.target.closest('.item[data-id]');
        if (item) toggle(Number(item.dataset.id));
    });
    $('feed').addEventListener('keydown', (e) => {
        const story = e.target.closest('.item[data-id]');
        if (story && (e.key === 'Delete' || e.key === 'Backspace')) return dismiss(story);
        if (e.key !== 'Enter' && e.key !== ' ') return;
        const item = e.target.closest('.item[data-id], .item[data-signal]');
        if (!item) return;
        e.preventDefault();
        item.click();
    });
    $('feed').addEventListener('mouseover', (e) => {
        const item = e.target.closest('.item[data-iso]');
        document.querySelectorAll('.news-mark.active').forEach((n) => n.classList.remove('active'));
        if (item?.dataset.iso) document.querySelector(`.news-mark[data-iso="${item.dataset.iso}"]`)?.classList.add('active');
    });

    // ---------- swiping a headline away ----------
    // Right to left takes a headline off your list (and the map) for good: the server keeps
    // it as one you weren't interested in. Its place says so for a few seconds, with Undo.

    const dismissed = new Set(JSON.parse($('dismissed').textContent));
    let sent = null;        // the news as the server sent it, before what you dismissed is left out
    let hiding = null;      // the one just dismissed, its Undo showing in its place
    let hidingTimer = 0;
    const UNDO_MS = 6000;
    const SWIPE_AWAY = 0.35;   // of the row's width

    function withoutDismissed(news) {
        return { ...news, stories: news.stories.filter((s) => s.id === hiding || !dismissed.has(s.id)) };
    }

    function dismiss(item) {
        const id = Number(item.dataset.id);
        if (openId === id) toggle(id);
        dismissed.add(id);
        hiding = id;
        clearTimeout(hidingTimer);
        hidingTimer = setTimeout(() => { hiding = null; show(sent, etag); }, UNDO_MS);
        show(sent, etag);
        fetch(url(`/api/dismiss/${id}`), { method: 'POST', credentials: 'same-origin' }).catch(() => {});
    }

    function restore(id) {
        dismissed.delete(id);
        hiding = null;
        clearTimeout(hidingTimer);
        show(sent, etag);
        fetch(url(`/api/dismiss/${id}`), { method: 'DELETE', credentials: 'same-origin' }).catch(() => {});
    }

    /** A headline follows the finger leftwards; past a third of its width it goes. Up and
     * down is the page scrolling, and a swipe isn't also a tap that opens it. */
    function startSwipes() {
        const feed = $('feed');
        let drag = null;
        let swiped = false;
        feed.addEventListener('pointerdown', (e) => {
            const item = e.target.closest('.item[data-id]');
            if (item && e.isPrimary && e.button === 0 && !e.target.closest('a, button')) {
                drag = { item, id: e.pointerId, x: e.clientX, y: e.clientY, dx: 0, moving: false };
            }
        });
        feed.addEventListener('pointermove', (e) => {
            if (!drag || e.pointerId !== drag.id) return;
            const dx = e.clientX - drag.x;
            const dy = e.clientY - drag.y;
            if (!drag.moving) {
                if (Math.abs(dy) > 10 && Math.abs(dy) > Math.abs(dx)) { drag = null; return; }
                if (dx > -12) return;
                drag.moving = true;
                drag.item.setPointerCapture(e.pointerId);
                drag.item.classList.add('swiping');
            }
            drag.dx = Math.min(0, dx);
            drag.item.style.transform = `translateX(${drag.dx}px)`;
        });
        const end = () => {
            if (!drag) return;
            const { item, dx, moving } = drag;
            drag = null;
            if (!moving) return;
            swiped = true;
            item.classList.remove('swiping');
            if (-dx > item.offsetWidth * SWIPE_AWAY) {
                item.style.transform = 'translateX(-100%)';
                item.classList.add('gone');
                setTimeout(() => dismiss(item), 180);
            } else {
                item.style.transform = '';
            }
        };
        feed.addEventListener('pointerup', end);
        feed.addEventListener('pointercancel', end);
        feed.addEventListener('click', (e) => {
            if (swiped) { swiped = false; e.stopPropagation(); }
        }, true);
    }

    // ---------- clocks + refresh ----------

    function tick() {
        if (data || failure) drawStatus();
    }

    /** Save what's on screen as seen, for the next visit (only today's stories are kept). */
    function remember() {
        if (data) store(SEEN_KEY, Object.fromEntries(data.stories.map((s) => [s.id, s.headline])));
    }

    // Leaving the page ends the visit: what was on screen is no longer news when you come back.
    // Coming back, the page asks for the news at once: it doesn't ask while it's hidden.
    document.addEventListener('visibilitychange', () => {
        if (document.hidden) { if (data) before = store(SEEN_KEY); return; }
        if (data) drawFeed();
        refresh();
    });

    let etag = null;   // of the data on screen: a poll that brings the same again isn't drawn again
    // The ETag as the server made it: the proxy, compressing, may mark it weak (W/).
    const strong = (tag) => tag?.replace(/^W\//, '') ?? null;

    /** Show news: the page's own (the server puts it in) or a poll's. */
    function show(news, tag) {
        sent = news;
        data = withoutDismissed(news);
        etag = tag;
        remember();
        drawFeed();
        drawZones();
        openAsked();
    }

    /** A notification's link names a story (#story-<id>): open it once it's on the page. */
    function openAsked() {
        const id = Number(location.hash.match(/^#story-(\d+)$/)?.[1]);
        if (!id || !data?.stories.some((s) => s.id === id)) return;
        history.replaceState(null, '', location.pathname + location.search);
        toggle(id, id);
        document.querySelector(`.item[data-id="${id}"]`)?.scrollIntoView({ block: 'center' });
    }
    window.addEventListener('hashchange', openAsked);

    async function refresh() {
        try {
            const res = await fetch(url('/api/situation'), { credentials: 'same-origin' });
            if (res.status === 401) {
                failure = 'signed-out';   // signed_out.js offers to sign in again
            } else if (!res.ok) {
                throw new Error(res.status);
            } else {
                failure = null;
                const tag = strong(res.headers.get('ETag'));
                if (!tag || tag !== etag) show(await res.json(), tag);
            }
        } catch (_) {
            failure = 'offline';
        }
        if (!data && failure) {
            $('feed').innerHTML = `<div class="empty">${failure === 'signed-out' ? 'Signed out.' : 'Can’t reach the server.'}
                <button type="button" class="btn retry">Try again</button></div>`;
        }
        drawStatus();
    }

    /** Fetch the news now (the server joins a fetch already running, and skips
     * one if the last was a minute or two ago), then show what it found. */
    async function syncNow() {
        if (syncing) return;
        syncing = true;
        $('syncButton').setAttribute('aria-busy', 'true');
        drawStatus();
        try {
            const res = await fetch(url('/api/sync'), { method: 'POST', credentials: 'same-origin' });
            if (res.status === 401) failure = 'signed-out';
        } catch (_) {
            failure = 'offline';
        }
        syncing = false;
        $('syncButton').removeAttribute('aria-busy');
        await refresh();
    }

    async function loadMap() {
        try {
            world = await (await fetch($('map').dataset.world)).json();
            drawMap();
            startGestures();
            render();
            if (data) drawFeed();   // the lead's locator needs the map
            drawZones();
        } catch (_) {
            $('map').outerHTML = '<p class="map-missing">The map didn’t load. The stories are all in the list.</p>';
        }
    }

    // ---------- the clock, and keeping the screen on ----------
    //
    // The time where you are, in the bar, redrawn as the minute turns over. F keeps the
    // screen on while the page is up (left on a monitor), and F again lets it sleep; the
    // bar says so while it's on. Browsers allow it only on a secure (https) page.

    let awake = false, wakeLock = null;

    function drawClock() {
        const now = new Date();
        const day = now.toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' });
        const time = now.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false });
        $('clock').dateTime = now.toISOString();
        $('clock').innerHTML = `<span class="day">${esc(day)}</span>${esc(time)}`;
        $('clock').title = awake ? (wakeLock ? 'Keeping the screen on (F to stop)' : 'Can’t keep the screen on here') : 'F keeps the screen on';
        $('clock').classList.toggle('awake', awake && !!wakeLock);
        drawZones();
        clearTimeout(drawClock.next);
        drawClock.next = setTimeout(drawClock, 60000 - (now % 60000) + 20);
    }

    /** The time where the news is: one clock per time zone of the places on the map, west to east. */
    function drawZones() {
        const box = $('zones');
        if (!box || !data || !world) return;
        const seen = new Map();
        for (const c of countries().sort((a, b) => a.top.x - b.top.x)) {
            const zone = c.top.zone;
            if (!zone || seen.has(zone)) continue;
            seen.set(zone, c);
        }
        box.innerHTML = [...seen.entries()].map(([zone, c]) => {
            let time = '';
            try { time = clockIn(zone).format(new Date()); } catch (_) { return ''; }
            return `<span class="zone ${c.kind}"><span class="zone-name">${esc(countryName(c.iso, c.place))}</span>${esc(time)}</span>`;
        }).join('');
        box.hidden = seen.size === 0;
    }

    async function keepAwake() {
        if (awake && !document.hidden && !wakeLock && navigator.wakeLock) {
            try {
                wakeLock = await navigator.wakeLock.request('screen');
                wakeLock.addEventListener('release', () => { wakeLock = null; drawClock(); });
            } catch (_) { wakeLock = null; }   // not a secure page, or the battery's low
        }
        drawClock();
    }

    function startAwake() {
        document.addEventListener('keydown', (e) => {
            if (e.key.toLowerCase() !== 'f' || e.metaKey || e.ctrlKey || e.altKey) return;
            if (e.target.closest('input, textarea, select, [contenteditable]')) return;
            awake = !awake;
            if (!awake) { wakeLock?.release().catch(() => {}); wakeLock = null; }
            keepAwake();
        });
        // The browser lets the screen sleep whenever the page is hidden: ask again on return.
        document.addEventListener('visibilitychange', keepAwake);
    }

    // Back (the phone's gesture, or the browser's) closes an open headline,
    // then the place or situation the list is showing, before leaving the page.
    // History keeps one entry per open layer, put back in line after every tap.
    const layers = [   // topmost first: [is it open?, close it]
        [() => openId != null, () => toggle(openId)],
        [() => filter != null, () => clearFilter()],
    ];
    let historyDepth = 0, ignoredPops = 0;
    function syncHistory() {
        const open = layers.filter(([isOpen]) => isOpen()).length;
        while (historyDepth < open) history.pushState({ layer: ++historyDepth }, '');
        if (historyDepth > open) { ignoredPops++; history.go(open - historyDepth); historyDepth = open; }
    }
    window.addEventListener('popstate', () => {
        if (ignoredPops) { ignoredPops--; return; }
        historyDepth = Math.max(0, historyDepth - 1);
        layers.find(([isOpen]) => isOpen())?.[1]();
        setTimeout(syncHistory, 0);
    });
    ['click', 'keydown', 'touchend'].forEach((ev) => document.addEventListener(ev, () => setTimeout(syncHistory, 0), true));

    function start() {
        $('syncButton').addEventListener('click', syncNow);
        startSwipes();
        startAwake();
        startLive();
        drawClock();
        tick();
        setInterval(tick, 15000);
        // The stories don't wait for the map: the list is what matters. The page came with them.
        loadMap();
        const news = $('news');
        show(JSON.parse(news.textContent), news.dataset.etag);
        drawStatus();
        setInterval(() => !document.hidden && refresh(), 60000);
        let resizing = null;
        window.addEventListener('resize', () => {
            clearTimeout(resizing);
            resizing = setTimeout(render, 150);
        });
        // The map redrawn whenever its size changes (the window, the panes, the phone's bars).
        new ResizeObserver(() => {
            measure();
            render();
        }).observe($('map').parentElement);
    }
    start();
})();
