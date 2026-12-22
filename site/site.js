/* Oxide · interactive product tour. No analytics, cookies or remote assets. */
(() => {
  'use strict';
  const get = id => document.getElementById(id);
  const all = selector => Array.from(document.querySelectorAll(selector));
  const motion = matchMedia('(prefers-reduced-motion: reduce)');
  const platform = navigator.userAgentData?.platform || navigator.platform;
  const isApple = /Mac|iP(hone|ad|od)/.test(platform);
  const handheld = navigator.userAgentData?.mobile || /Android|iPhone|iPad|iPod/.test(navigator.userAgent) ||
    (isApple && navigator.maxTouchPoints > 1);
  const header = get('header');
  const menu = get('hamburger');
  const navigation = get('navigation');
  const toggle = get('toggle-platforms');
  const dropdown = get('platforms');
  const search = get('open-palette');
  const palette = get('palette');
  const viewer = get('viewer');

  function updatePlatform() {
    if (isApple) {
      all('[data-mod]').forEach(key => { key.textContent = '⌘'; });
      search.title = 'Search this site (⌘ K)';
      search.setAttribute('aria-label', '⌘ K · Search this site');
      search.setAttribute('aria-keyshortcuts', 'Meta+K /');
    }
    const primary = get('primary-download');
    if (primary.hasAttribute('data-source')) return;
    const name = isApple ? 'macOS' : /Linux/.test(platform) ? 'Linux' : /Win/.test(platform) ? 'Windows' : '';
    const label = primary.querySelector('.download-label');
    const icon = primary.querySelector('.os-slot > :first-child');
    if (handheld || !name) {
      primary.href = '#download';
      icon.replaceWith(document.querySelector('.nav-download .icon').cloneNode(true));
      label.textContent = 'Download Oxide';
    } else {
      const options = all('#platforms [data-platform="' + name + '"]');
      const [row] = options;
      if (!row) {
        primary.href = '#download';
        label.textContent = 'Get Oxide';
        return;
      }
      // macOS may report Intel on Apple silicon. Offer both downloads when
      // the browser does not already identify a particular architecture.
      const cpu = /aarch64|arm64/i.test(navigator.platform) ? 'arm64' :
        /x86_64|amd64/i.test(navigator.platform) ? 'x64' : '';
      const known = name === 'Linux' && cpu && options.find(a => a.dataset.arch === cpu);
      if (options.length === 1 || known) {
        primary.href = (known || row).href;
      } else {
        primary.href = '#native';
        primary.addEventListener('click', event => {
          if (event.ctrlKey || event.shiftKey || event.metaKey || event.altKey) return;
          event.preventDefault();
          event.stopPropagation();
          toggleMenu(toggle);
          if (!dropdown.hidden) row.focus({preventScroll: true});
        });
      }
      icon.replaceWith(row.firstElementChild.cloneNode(true));
      const suffix = document.createElement('span');
      suffix.className = 'platform-name';
      suffix.textContent = ' for ' + name;
      label.replaceChildren('Download', suffix);
      primary.setAttribute('aria-label', label.textContent);
    }
  }

  function expand(button, show) {
    button.setAttribute('aria-expanded', String(show));
    if (button === toggle) dropdown.hidden = !show;
    else navigation.classList.toggle('open', show);
  }
  function toggleMenu(button) {
    const open = button.getAttribute('aria-expanded') === 'true';
    expand(menu, false);
    expand(toggle, false);
    expand(button, !open);
  }
  menu.addEventListener('click', event => {
    toggleMenu(menu);
    if (!event.detail && navigation.classList.contains('open')) navigation.querySelector('a').focus();
  });
  menu.addEventListener('keydown', event => {
    if (event.key !== 'ArrowDown') return;
    event.preventDefault();
    expand(menu, true);
    navigation.querySelector('a').focus();
  });
  toggle.addEventListener('click', event => {
    toggleMenu(toggle);
    if (!event.detail && !dropdown.hidden) dropdown.querySelector('a').focus({preventScroll:true});
  });
  document.addEventListener('click', event => {
    if (!toggle.contains(event.target)) expand(toggle, false);
    if (!menu.contains(event.target)) expand(menu, false);
  });
  document.addEventListener('focusin', event => {
    if (!event.target.closest('.split-download')) expand(toggle, false);
    if (!header.contains(event.target)) expand(menu, false);
  });
  function moveIndex(event, at, length) {
    if (event.key === 'Home') return 0;
    if (event.key === 'End') return length - 1;
    if (['ArrowLeft', 'ArrowUp'].includes(event.key)) return (at + length - 1) % length;
    if (['ArrowRight', 'ArrowDown'].includes(event.key)) return (at + 1) % length;
    return null;
  }
  document.querySelector('.split-download').addEventListener('keydown', event => {
    if (!['ArrowDown','ArrowUp','Home','End'].includes(event.key)) return;
    const entries = all('#platforms a');
    const at = entries.indexOf(event.target);
    event.preventDefault();
    expand(toggle, true);
    entries[moveIndex(event, at < 0 && event.key === 'ArrowUp' ? 0 : at, entries.length)].focus();
  });
  // One highlight follows the pointer, keyboard focus or the current section.
  // Read offsets only when the target or its metrics change.
  const links = all('#navigation a[href^="#"]');
  const sections = links.map(a => document.querySelector(a.hash));
  const compact = matchMedia('(max-width: 840px)');
  let lastSection = -1;
  let pointed;
  let queued = 0;
  let contracted = false;
  function indicate() {
    const focused = navigation.querySelector('a:focus-visible');
    const target = pointed || focused || links[lastSection];
    if (!target || compact.matches) {
      navigation.classList.remove('tracking');
      return;
    }
    const x = target.offsetLeft;
    const w = target.offsetWidth;
    navigation.style.setProperty('--nav-x', x + 'px');
    navigation.style.setProperty('--nav-w', w + 'px');
    navigation.classList.add('tracking');
  }
  navigation.addEventListener('pointerover', event => {
    if (event.pointerType === 'touch') return;
    pointed = event.target.closest('a');
    indicate();
  });
  navigation.addEventListener('pointerleave', () => { pointed = undefined; indicate(); });
  navigation.addEventListener('focusin', indicate);
  navigation.addEventListener('focusout', () => requestAnimationFrame(indicate));
  navigation.addEventListener('keydown', event => {
    if (!event.target.matches('a') || event.metaKey || event.ctrlKey || event.altKey) return;
    const items = Array.from(navigation.querySelectorAll('a'));
    const at = items.indexOf(event.target);
    const vertical = event.key === 'ArrowDown' || event.key === 'ArrowUp';
    if (!compact.matches && vertical) return;
    const next = vertical ? (at + (event.key === 'ArrowDown' ? 2 : -2) + items.length) % items.length :
      moveIndex(event, at, items.length);
    if (next === null) return;
    event.preventDefault();
    pointed = undefined;
    items[next].focus({preventScroll:true});
  });
  compact.addEventListener('change', () => {
    pointed = undefined;
    expand(menu, false);
    indicate();
  });
  if ('ResizeObserver' in window) {
    const monitor = new ResizeObserver(indicate);
    monitor.observe(navigation);
    for (const link of navigation.querySelectorAll('a')) monitor.observe(link);
  }
  function pinHeader() {
    queued = 0;
    const y = innerHeight * .42;
    let index = -1;
    for (let i=0; i<sections.length; i++) {
      const rect = sections[i].getBoundingClientRect();
      if (rect.top <= y && rect.bottom >= y) {
        if (index < 0 || location.hash === links[i].hash) index = i;
      }
    }
    const small = scrollY > (contracted ? 18 : 54);
    if (contracted !== small) {
      contracted = small;
      header.classList.toggle('pinned', small);
    }
    if (lastSection === index) return;
    links[lastSection]?.removeAttribute('aria-current');
    links[index]?.setAttribute('aria-current', 'location');
    lastSection = index;
    indicate();
  }
  function scheduleHeader() { if (!queued) queued = requestAnimationFrame(pinHeader); }
  window.addEventListener('scroll', scheduleHeader, { passive: true });
  window.addEventListener('resize', scheduleHeader);
  window.addEventListener('hashchange', scheduleHeader);
  updatePlatform();
  pinHeader();

  // Light only existing map dots, in a small region around the pointer.
  // Stop painting as soon as the pointer and the light come to rest.
  function lightMap() {
    const canvas = get('embers');
    const dots = get('land');
    const context = canvas.getContext('2d');
    if (!context) return;
    let x = 0, y = 0, tx = 0, ty = 0, level = 0, active = false;
    let last = 0, pending = 0;
    const radius = 154;
    function frame(time) {
      pending = 0;
      const dt = Math.min(60, time - last);
      last = time;
      const ease = 1 - Math.exp(-dt / 90);
      x += (tx - x) * ease;
      y += (ty - y) * ease;
      level += (Number(active) - level) * ease;
      context.clearRect(0, 0, canvas.width, canvas.height);
      if (level < .006 && !active) { level = 0; return; }
      const light = context.createRadialGradient(x, y, 0, x, y, radius);
      light.addColorStop(0, '#ff926b');
      light.addColorStop(.22, '#ff8156a8');
      light.addColorStop(.65, '#ff77482f');
      light.addColorStop(1, '#ff774800');
      context.save();
      context.beginPath();
      context.rect(x - radius, y - radius, radius * 2, radius * 2);
      context.clip();
      context.drawImage(dots, 0, 0);
      context.globalAlpha = level * .59;
      context.globalCompositeOperation = 'source-in';
      context.fillStyle = light;
      context.fillRect(x - radius, y - radius, radius * 2, radius * 2);
      context.restore();
      if (Math.abs(tx - x) + Math.abs(ty - y) > .3 || Math.abs(Number(active) - level) > .006) schedule();
    }
    function schedule() {
      if (!pending) pending = requestAnimationFrame(frame);
    }
    function leave() {
      active = false;
      if (level > 0) schedule();
    }
    const area = document.querySelector('.opening');
    area.addEventListener('pointermove', event => {
      if (event.pointerType === 'touch' || motion.matches || !dots.naturalWidth) return;
      const bounds = canvas.getBoundingClientRect();
      if (event.clientY < bounds.top || event.clientY > bounds.bottom) return leave();
      tx = (event.clientX - bounds.left) / bounds.width * canvas.width;
      ty = (event.clientY - bounds.top) / bounds.height * canvas.height;
      if (!active && level < .01) { x = tx; y = ty; }
      active = true;
      schedule();
    }, { passive: true });
    area.addEventListener('pointerleave', leave);
    window.addEventListener('blur', leave);
    motion.addEventListener('change', leave);
  }


  // Both galleries use full-resolution local screenshots. Keep each selection
  // synchronized with its keyboard focus target, caption, URL and zoom view.
  function srcFor(id) { return 'assets/previews/' + id + '.webp'; }
  const views = [
    {id: "editor", label: "Editor", desc: "Jump to a file, line or symbol from Quick Open.", keys: "Ctrl P", alt: "Explorer with Material file icons, tabs and a TypeScript file in the native Oxide editor"},
    {id: "completions", label: "IntelliSense", desc: "Inspect suggestions and parameter types as you write.", keys: "Ctrl Space", alt: "TypeScript array method suggestions for the timeline frames in animation.ts"},
    {id: "search", label: "Search", desc: "Edit matching lines across multiple files in a single view.", keys: "Ctrl Shift F", alt: "Matches across two TypeScript files in Oxide project search"},
    {id: "changes", label: "Changes", desc: "Compare edits with the saved file before writing to disk.", keys: "", alt: "A red and green inline comparison of unsaved TypeScript edits in animation.ts"},
    {id: "extensions", label: "Extensions", desc: "Search Open VSX and inspect available extensions.", keys: "Ctrl Shift X", alt: "Extensions view in Oxide with real Open VSX search results"}
  ];
  const agents = [
    {id:'agents', label:'Agents', icon:'agent', desc:'Find Codex, Claude and Gemini in the ACP Registry. Review the launch command before you connect.',alt:'The live ACP Registry in Oxide with Codex, Claude Agent and Gemini CLI'},
    {id:'chat', label:'Chat', icon:'chat', desc:'Attach files and selected code to a conversation in the editor sidebar.',alt:'Oxide chat beside an open TypeScript document'},
    {id:'mcp', label:'MCP', icon:'mcp', desc:'Browse Model Context Protocol servers, inspect their tools and approve calls.',alt:'The MCP Registry displaying remote and local server connections'},
    {id:'skills', label:'Skills', icon:'skills', desc:'Preview instructions from skills.sh and attach installed skills with a slash command.',alt:'The skills registry with installation counts and preview controls'}
  ];
  const themes = [
    { id: 'editor', label: 'Dark 2026', tint: '#ff7b72' },
    { id: 'light', label: 'Light 2026', tint: '#cf222e' },
    { id: 'dracula', label: 'Dracula', tint: '#FF79C6' },
    { id: 'nord', label: 'Nord', tint: '#81A1C1' },
    { id: 'mocha', label: 'Mocha', tint: '#cba6f7' },
    { id: 'tokyo', label: 'Tokyo Night', tint: '#bb9af7' },
    { id: 'onedark', label: 'One Dark Pro', tint: '#c678dd' },
    { id: 'solarized', label: 'Solarized', tint: '#859900' }
  ];
  function swipe(element, callback) {
    let point;
    element.addEventListener('touchstart', event => {
      point = event.touches.length === 1 ? event.touches[0] : null;
    }, { passive: true });
    element.addEventListener('touchend', event => {
      if (!point) return;
      const end = event.changedTouches[0];
      const dx = end.screenX - point.screenX;
      const dy = end.screenY - point.screenY;
      if (Math.abs(dx) > Math.max(50, Math.abs(dy) * 2)) callback(dx < 0 ? 1 : -1);
      point = null;
    }, { passive: true });
  }
  // Match the focus halo to the pointer without changing hit targets.
  function buttonLight(surface) {
    let frame = 0, x = 0, y = 0;
    surface.addEventListener('pointermove', event => {
      if (motion.matches || event.pointerType !== 'mouse') return;
      x = event.clientX;
      y = event.clientY;
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        const bounds = surface.getBoundingClientRect();
        surface.style.setProperty('--light-x', (x - bounds.left) + 'px');
        surface.style.setProperty('--light-y', (y - bounds.top) + 'px');
      });
    }, { passive: true });
  }
  all('.split-download, .hero-actions .github').forEach(buttonLight);

  // The selected background travels between tabs, including after a font
  // load, display rotation, keyboard navigation or a swipe on the preview.
  function rail(container) {
    const move = () => {
      const current = container.querySelector('[aria-selected="true"]');
      if (!current) return;
      container.style.setProperty('--tab-left', current.offsetLeft + 'px');
      container.style.setProperty('--tab-width', current.offsetWidth + 'px');
    };
    move();
    if ('ResizeObserver' in window) {
      const observer = new ResizeObserver(move);
      observer.observe(container);
      for (const child of container.children) observer.observe(child);
    } else {
      window.addEventListener('resize', move);
    }
    document.fonts.ready.then(() => {
      move();
      requestAnimationFrame(() => container.classList.add('measured'));
    });
    return move;
  }

  const builds = get('download-tabs');
  const choices = all('#download-tabs [role="tab"]');
  const roster = choices.map(item => get(item.getAttribute('aria-controls')));
  const slideBuilds = rail(builds);
  function showBuild(index, focus = false, animate = true) {
    const changed = choices[index].getAttribute('aria-selected') !== 'true';
    choices.forEach((tab, n) => {
      tab.setAttribute('aria-selected', String(n === index));
      tab.tabIndex = n === index ? 0 : -1;
      roster[n].hidden = n !== index;
    });
    slideBuilds();
    if (focus) choices[index].focus({ preventScroll: true });
    if (changed && animate && !motion.matches) {
      const nodes = roster[index].querySelectorAll('p, .platform-card');
      nodes.forEach((node, n) => {
        node.getAnimations?.().forEach(animation => animation.cancel());
        node.animate?.([{opacity: 0, transform: 'translateY(7px)'}, {opacity: 1, transform: 'none'}],
          {duration: 300, delay: n * 32, easing: 'cubic-bezier(.22,1,.36,1)', fill: 'backwards'});
      });
    }
  }
  choices.forEach((tab, index) => {
    const select = n => {
      showBuild(n, true);
      if (roster.some(panel => panel && location.hash === '#' + panel.id)) {
        history.replaceState(null, '', '#' + roster[n].id);
      }
    };
    tab.addEventListener('click', () => select(index));
    tab.addEventListener('keydown', event => {
      const adjacent = moveIndex(event, index, choices.length);
      if (adjacent === null) return;
      event.preventDefault();
      select(adjacent);
    });
  });
  const chooseFromHash = () => {
    const n = roster.findIndex(panel => location.hash === '#' + panel.id);
    if (n >= 0) {
      showBuild(n);
      get('download').scrollIntoView({block: 'start'});
    } else if (location.hash === '#download') showBuild(0);
  };
  const downloadIndex = hash => Math.max(0, roster.findIndex(panel => panel && hash === '#' + panel.id));
  all('a[href="#native"],a[href="#workbench"],a[href="#portable"],a[href="#download"]').forEach(link => {
    link.addEventListener('click', () => showBuild(downloadIndex(link.hash)));
  });
  showBuild(downloadIndex(location.hash), false, false);
  window.addEventListener('hashchange', chooseFromHash);
  if (roster.some(panel => panel && location.hash === '#' + panel.id)) chooseFromHash();

  // Never wait on a network image with an empty frame. Only the most recent
  // choice can finish a transition, even on a slow connection.
  const transitions = new WeakMap();
  function showShot(link, item, step = 1) {
    const path = srcFor(item.id);
    const img = link.querySelector('img');
    link.href = path;
    link.setAttribute('aria-label', 'Enlarge ' + item.label + ' screenshot');
    if (img.getAttribute('src') === path) return;
    const generation = (transitions.get(img) || 0) + 1;
    transitions.set(img, generation);
    const canAnimate = img.animate && !motion.matches && !viewer.open;
    let previous = link.querySelector('.previous-shot');
    if (img.complete && img.naturalWidth && canAnimate) {
      previous?.remove();
      previous = img.cloneNode(false);
      previous.removeAttribute('id');
      previous.alt = '';
      previous.className = 'previous-shot';
      previous.setAttribute('aria-hidden', 'true');
      previous.loading = 'eager';
      link.insertBefore(previous, link.querySelector('.expand'));
    }
    if (previous) previous.getAnimations?.().forEach(a => a.cancel());
    img.getAnimations?.().forEach(a => a.cancel());
    img.loading = 'eager';
    img.src = path;
    img.alt = item.alt || 'Oxide using the ' + item.label + ' theme';
    const finish = () => {
      if (generation !== transitions.get(img)) return;
      if (!canAnimate || motion.matches || !img.naturalWidth) {
        previous?.remove();
        return;
      }
      const timing = {duration: 310, easing: 'cubic-bezier(.22, 1, .32, 1)'};
      img.animate([{transform:'translateX(' + step * 9 + 'px)', opacity:.45}, {transform:'none',opacity:1}], timing);
      if (previous) {
        const fade = previous.animate([{opacity:1},{opacity:0}], {...timing,duration:230,fill:'forwards'});
        fade.onfinish = () => { if (transitions.get(img) === generation) previous.remove(); };
      }
    };
    if (img.decode) img.decode().then(finish, finish);
    else if (img.complete) finish();
    else img.addEventListener('load', finish, { once: true });
  }
  function showView(entry) {
    get('panel').setAttribute('aria-labelledby', 'tab-' + entry.id);
    get('view-description').textContent = entry.desc;
    const keys = get('view-keys');
    keys.replaceChildren();
    keys.hidden = !entry.keys;
    if (entry.keys) {
      for (const value of entry.keys.split(' ')) {
        const key = document.createElement('kbd');
        key.textContent = isApple && value === 'Ctrl' ? '⌘' : value;
        keys.appendChild(key);
      }
    }
  }
  function gallery(items, container, preview, attribute) {
    const buttons = Array.from(container.querySelectorAll('button'));
    const isTheme = attribute === 'aria-checked';
    const updateRail = isTheme ? null : rail(container);
    let index = Math.max(0, buttons.findIndex(button => button.getAttribute(attribute) === 'true'));
    function select(i, focus = false) {
      const step = i < index ? -1 : 1;
      index = (i + items.length) % items.length;
      const item = items[index];
      const active = buttons[index];
      buttons.forEach((button, pos) => {
        button.setAttribute(attribute, String(pos === index));
        button.tabIndex = pos === index ? 0 : -1;
      });
      if (focus) active.focus({ preventScroll: true });
      if (!isTheme) {
        updateRail();
        const row = container.parentElement;
        if (row.scrollWidth > row.clientWidth) {
          const tab = active.getBoundingClientRect();
          const clip = row.getBoundingClientRect();
          row.scrollBy({ left: tab.left - clip.left + (tab.width - clip.width) / 2,
            behavior: motion.matches ? 'instant' : 'smooth' });
        }
        if (container === get('editor-tabs')) {
          showView(item);
        } else {
          switchAgent(item, index);
        }
      } else {
        preview.parentElement.style.setProperty('--theme-tint', item.tint);
        updateDeck(index);
      }
      showShot(preview, item, step);
    }
    buttons.forEach((button, i) => {
      button.addEventListener('click', () => select(i));
      if (!navigator.connection?.saveData) {
        const warm = () => {
          const preload = new Image();
          preload.src = srcFor(items[i].id);
        };
        button.addEventListener('pointerenter', warm, {once:true});
        button.addEventListener('focus', warm, {once:true});
      }
    });
    container.addEventListener('keydown', event => {
      if (!isTheme && ['ArrowDown', 'ArrowUp'].includes(event.key)) return;
      const i = moveIndex(event, index, items.length);
      if (i !== null) {
        event.preventDefault();
        select(i, true);
      }
    });
    swipe(preview, step => select(index + step));
    return { select, items, get index() { return index; } };
  }
  const editorGallery = gallery(views, get('editor-tabs'), get('preview'), 'aria-selected');
  const agentGallery = gallery(agents, get('agent-tabs'), get('agent-preview'), 'aria-selected');
  const themeGallery = gallery(themes, document.querySelector('.theme-options'), get('theme-preview'), 'aria-checked');

  function updateDeck(index) {
    const current = themes[index];
    const theater = get('theme-deck');
    const root = get('themes');
    root.style.setProperty('--look', current.tint);
    get('look-name').textContent = current.label;
    get('look-info').textContent = String(index + 1).padStart(2,'0') + ' of ' + String(themes.length).padStart(2,'0');
    for (const wing of theater.querySelectorAll('.wing')) {
      const step = Number(wing.dataset.step);
      const neighbor = themes[(index + step + themes.length) % themes.length];
      wing.setAttribute('aria-label', 'Preview ' + neighbor.label);
      const frame = wing.querySelector('img');
      frame.src = srcFor(neighbor.id);
      frame.decode?.().then(() => {
        if (motion.matches || viewer.open || frame.getAttribute('src') !== srcFor(neighbor.id)) return;
        frame.animate?.([{opacity:.55, translate:(step * 11) + 'px 0'},{opacity:1, translate:'0 0'}],
          {duration:350,easing:'cubic-bezier(.22,1,.36,1)'});
      }).catch(() => {});
    }
  }
  for (const element of all('#theme-deck [data-step]')) {
    if (element.classList.contains('wing')) element.tabIndex = -1;
    element.addEventListener('click', () => themeGallery.select(themeGallery.index + Number(element.dataset.step)));
  }
  const agentCard = get('agent-frame');
  const graph = document.querySelector('.constellation');
  function switchAgent(item, index) {
    const showing = index !== 0;
    if (showing) showShot(agentCard, item);
    graph.hidden = showing;
    agentCard.hidden = !showing;
    get('close-agent-frame').hidden = !showing;
    const more = get('agent-' + item.id);
    get('agent-panel').setAttribute('aria-labelledby', more.id);
    get('agent-caption').textContent = item.desc;
    if (!motion.matches) {
      const stage = showing ? agentCard : graph;
      stage.animate?.([{opacity:0,translate:'0 5px'},{opacity:1,translate:'0 0'}],{duration:240,easing:'cubic-bezier(.22,1,.36,1)'});
    }
  }
  get('close-agent-frame').addEventListener('click', () => agentGallery.select(0,true));
  all('.peer').forEach(button => button.addEventListener('click', () => {
    const index = agents.findIndex(view => view.id === button.dataset.agent);
    agentGallery.select(index,index !== 0);
    if (!index) get('agent-preview').click();
  }));
  const detail = document.querySelector('.wall-hint span');
  for (const tile of all('.package-tile')) {
    const update = () => { detail.textContent = tile.dataset.title; };
    tile.addEventListener('pointerenter',update);
    tile.addEventListener('focus',update);
  }
  // CSS controls hover and pressed states, with a paint-only highlight
  // on the wordmark. No idle animation work runs outside the viewport.
  const signature = document.querySelector('.word-cut');
  signature.addEventListener('pointermove', e => {
    if (motion.matches || e.pointerType !== 'mouse') return;
    signature.style.setProperty('--shine', (e.offsetX / signature.clientWidth * 100).toFixed(2) + '%');
  }, {passive:true});
  if ('IntersectionObserver' in window) {
    const watch = new IntersectionObserver(records => {
      for (const record of records) {
        const el = record.target;
        el.classList.toggle('seen',record.isIntersecting);
        if (!record.isIntersecting || motion.matches || el.dataset.shown) continue;
        el.dataset.shown = 'true';
        const pieces = el.querySelectorAll('.package-tile,.peer,.app-tile,.key-row');
        pieces.forEach((child,k) => child.animate?.(
          [{opacity:0,transform:'translateY(12px) scale(.94)'},{opacity:1,transform:'none'}],
          {duration:535,delay:35*k,easing:'cubic-bezier(.22,1,.36,1)',fill:'backwards'}
        ));
      }
    }, {rootMargin:'0px 0px -2% 0px'});
    all('.tool-art,.workshop,.downloads').forEach(el => watch.observe(el));
  }

  const image = get('image-view');
  const zoom = get('zoom');
  const viewport = image.parentElement;
  let activeGallery, slideIndex, followPreview;
  function setZoom(enabled, pointer) {
    const text = enabled ? 'Zoom out' : 'Zoom in';
    zoom.title = text;
    zoom.setAttribute('aria-label', text);
    const bounds = viewport.getBoundingClientRect();
    const scale = Math.min(1, bounds.width / image.naturalWidth, bounds.height / image.naturalHeight);
    const px = pointer ? pointer.clientX - bounds.left : bounds.width / 2;
    const py = pointer ? pointer.clientY - bounds.top : bounds.height / 2;
    // At zoom, display the screenshot at an integral multiple of its dimensions.
    const width = image.naturalWidth * (scale > .7 ? 2 : 1);
    viewer.style.setProperty('--zoom-width', width + 'px');
    viewer.classList.toggle('zoomed', enabled);
    if (!enabled) return viewport.scrollTo(0, 0);
    // Keep the pixel under the pointer in place on both portrait and landscape screens.
    const multiplier = image.offsetWidth / (image.naturalWidth * scale);
    const left = image.offsetWidth / 2 + (px - bounds.width / 2) * multiplier - px;
    const top = image.offsetHeight / 2 + (py - bounds.height / 2) * multiplier - py;
    viewport.scrollTo(left, top);
  }
  function showSlide(index) {
    const { items } = activeGallery;
    slideIndex = (index + items.length) % items.length;
    if (followPreview) activeGallery.select(slideIndex);
    const item = items[slideIndex];
    setZoom(false);
    image.src = srcFor(item.id);
    image.alt = item.alt || 'Oxide using the ' + item.label + ' theme';
    get('image-label').textContent = item.label;
    get('image-position').textContent = (slideIndex + 1) + ' / ' + items.length;
  }
  function registerViewer(link, target, fixed) {
    link.addEventListener('click', event => {
      if (event.ctrlKey || event.shiftKey || event.metaKey || event.altKey || !viewer.showModal) return;
      event.preventDefault();
      activeGallery = target;
      followPreview = fixed === undefined;
      viewer.showModal();
      showSlide(fixed ?? target.index);
    });
  }
  registerViewer(get('preview'), editorGallery);
  registerViewer(get('theme-preview'), themeGallery);
  registerViewer(get('agent-preview'), agentGallery);
  registerViewer(get('agent-frame'), agentGallery);
  registerViewer(get('market-preview'), editorGallery, views.findIndex(v => v.id === 'extensions'));
  zoom.addEventListener('click', () => setZoom(!viewer.classList.contains('zoomed')));
  let drag = null;
  let panned = false;
  image.addEventListener('pointerdown', event => {
    panned = false;
    if (!viewer.classList.contains('zoomed') || event.pointerType === 'touch' || event.button !== 0) return;
    drag = {
      x: event.clientX, y: event.clientY,
      left: viewport.scrollLeft, top: viewport.scrollTop,
    };
    image.setPointerCapture(event.pointerId);
  });
  image.addEventListener('pointermove', event => {
    if (!drag) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (!panned && Math.hypot(dx, dy) < 4) return;
    panned = true;
    viewport.classList.add('panning');
    viewport.scrollTo(drag.left - dx, drag.top - dy);
  });
  image.addEventListener('lostpointercapture', () => {
    drag = null;
    viewport.classList.remove('panning');
  });
  image.addEventListener('click', event => {
    if (!panned) setZoom(!viewer.classList.contains('zoomed'), event);
  });
  get('next').addEventListener('click', () => showSlide(slideIndex + 1));
  get('prev').addEventListener('click', () => showSlide(slideIndex - 1));
  swipe(viewport, step => {
    if (!viewer.classList.contains('zoomed')) showSlide(slideIndex + step);
  });
  viewer.addEventListener('keydown', event => {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    if (['=', '+', '-', '0'].includes(event.key)) {
      event.preventDefault();
      const zoomed = ['=', '+'].includes(event.key);
      if (zoomed !== viewer.classList.contains('zoomed')) setZoom(zoomed);
      return;
    }
    if (event.key === 'ArrowUp' || event.key === 'ArrowDown') return;
    if (viewer.classList.contains('zoomed') && event.target === viewport) return;
    const position = moveIndex(event, slideIndex, activeGallery.items.length);
    if (position === null) return;
    event.preventDefault();
    showSlide(position);
  });
  all('[data-close]').forEach(button => button.addEventListener('click', () => button.closest('dialog').close()));
  for (const dialog of [viewer, palette]) {
    dialog.addEventListener('click', event => {
      if (event.target === dialog) dialog.close();
    });
  }


  // Search the page itself. Preview commands switch to the exact view,
  // and a matched question opens its own answer.
  function commandSearch() {
    const input = get('query');
    const list = get('matches');
    const commands = [];
    function add(label, icon, group, words, run) {
      commands.push({ label, icon, group, terms: [label, group, words].join(' ').toLowerCase(), run });
    }
    function jump(id, focus = get(id)) {
      if (location.hash !== '#' + id) location.hash = id;
      else get(id).scrollIntoView();
      if (focus.tabIndex < 0 && !focus.hasAttribute('tabindex')) focus.tabIndex = -1;
      focus.focus({ preventScroll: true });
    }
    add('Download Oxide', 'download', 'Get started', 'windows linux mac os build release install x64 arm64 apple silicon source', () => {
      showBuild(0);
      jump('download', choices[0]);
    });
    add('Download Oxide Workbench', 'window', 'Get started', 'extension support compatibility code oss', () => {
      showBuild(1);
      jump('workbench', choices[1]);
    });
    add('Try smooth typing', 'caret', 'Feature', 'animation motion fps VSync rust cursor example', () => jump('features', get('try-typing')));
    add('Explore color themes', 'palette', 'Feature', 'color palette material file icons appearance', () => jump('themes'));
    add('Extension support', 'extensions', 'Feature', 'Open VSX VSIX package marketplace', () => jump('extensions'));
    views.forEach((view, index) => {
      const symbol = get('tab-' + view.id).dataset.symbol;
      add(view.label, symbol, 'Preview', view.desc + ' ' + view.keys, () => {
        editorGallery.select(index);
        jump('editor', get('tab-' + view.id));
      });
    });
    themes.forEach((theme, index) => {
      add(theme.label, 'palette', 'Theme', 'color themes appearance', () => {
        themeGallery.select(index);
        jump('themes', all('[data-theme]')[index]);
      });
    });
    agents.forEach((entry,index) => {
      add(entry.label, entry.icon, 'Agent tools', entry.desc, () => {
        agentGallery.select(index);
        jump('agents',get('agent-' + entry.id));
      });
    });
    const questions = all('.questions details');
    const revealAnswer = () => {
      const answer = questions.find(el => '#' + el.id === location.hash);
      if (answer) answer.open = true;
    };
    window.addEventListener('hashchange', revealAnswer);
    document.querySelector('footer a[href="#privacy"]').addEventListener('click', () => { get('privacy').open = true; });
    revealAnswer();
    questions.forEach(item => {
      const label = item.querySelector('summary');
      add(label.textContent.trim(), 'book', 'FAQ', item.textContent, () => {
        item.open = true;
        jump(item.id, label);
      });
    });
    add('Changelog', 'book', 'Docs', 'updates versions release history', () => get('navigation').closest('body').querySelector('.release').click());
    add('Documentation', 'book', 'Docs', 'guide docs help readme', () => get('navigation').querySelector('.external').click());
    add('Source code', 'code', 'GitHub ↗', 'open repository code rust', () => document.querySelector('.github').click());
    add('Release notes', 'terminal', 'GitHub ↗', 'version latest updates new', () => document.querySelector('.release').click());
    let matches = [];
    let selected = -1;
    function select(index, scroll = true) {
      list.children[selected]?.setAttribute('aria-selected', 'false');
      selected = index;
      const option = list.children[selected];
      option.setAttribute('aria-selected', 'true');
      input.setAttribute('aria-activedescendant', option.id);
      if (scroll) option.scrollIntoView({ block: 'nearest', behavior: 'instant' });
    }
    function run(command) {
      palette.close();
      command.run();
    }
    function find() {
      const terms = input.value.toLowerCase().trim().split(/\s+/);
      matches = commands.filter(entry => terms.every(word => entry.terms.includes(word)));
      selected = -1;
      input.removeAttribute('aria-activedescendant');
      list.replaceChildren();
      if (!matches.length) {
        const empty = document.createElement('p');
        empty.textContent = 'No results. Try “themes” or “download”.';
        empty.className = 'empty';
        empty.setAttribute('role', 'status');
        list.appendChild(empty);
        return;
      }
      matches.forEach((entry, index) => {
        const option = document.createElement('div');
        option.className = 'result';
        option.id = 'match-' + index;
        option.setAttribute('role', 'option');
        option.setAttribute('aria-selected', 'false');
        const icon = search.querySelector('svg').cloneNode(true);
        icon.querySelector('use').setAttribute('href', '#i-' + entry.icon);
        const group = document.createElement('span');
        group.textContent = entry.group;
        option.append(icon, entry.label, group);
        option.addEventListener('pointermove', () => { if (index !== selected) select(index, false); });
        option.addEventListener('mousedown', event => event.preventDefault());
        option.addEventListener('click', () => run(entry));
        list.appendChild(option);
      });
      list.scrollTop = 0;
      select(0, false);
    }
    function open() {
      if (palette.open || viewer.open) return;
      expand(menu, false);
      expand(toggle, false);
      input.value = '';
      find();
      palette.showModal();
      input.focus();
    }
    input.addEventListener('input', find);
    input.addEventListener('keydown', event => {
      if (!matches.length || event.isComposing) return;
      if (event.key === 'Enter') {
        event.preventDefault();
        run(matches[selected]);
      } else if (['ArrowDown', 'ArrowUp'].includes(event.key)) {
        event.preventDefault();
        select(moveIndex(event, selected, matches.length));
      }
    });
    search.addEventListener('click', open);
    document.addEventListener('keydown', event => {
      if (event.key === 'Escape') {
        if (!dropdown.hidden) {
          expand(toggle, false);
          toggle.focus();
        }
        if (navigation.classList.contains('open')) {
          expand(menu, false);
          menu.focus();
        }
        return;
      }
      if (event.altKey || viewer.open || event.isComposing) return;
      const ctrlK = (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k';
      if (ctrlK || (event.key === '/' && !event.target.matches('input,textarea'))) {
        event.preventDefault();
        open();
      }
    });
  }


  // The sample edits plain text in a real textarea. It never evaluates,
  // saves or transmits that text. The overlay supplies color and motion.
  function typingSample() {
    const demo = get('motion-demo');
    const input = get('typing');
    const toggle = get('motion-toggle');
    const highlight = get('highlight');
    const gutter = demo.querySelector('.line-nums');
    const cursor = demo.querySelector('.cursor');
    const line = demo.querySelector('.cursor-line');
    const ink = demo.querySelector('.ink');
    const copy = demo.querySelector('[data-action="copy"]');
    const feedback = get('sample-feedback');
    const description = get('sample-description');
    const status = description.textContent;
    let language = 0;
    const tabs = all('.file-tab');
    const samples = [
      { label:'Rust', source:input.defaultValue },
      { label:'TypeScript', source:'function hello() {\n  const name = "Oxide";\n  console.log(name);\n}\n\nhello();' },
      { label:'Python', source:'def hello():\n    name = "Oxide"\n    print(name)\n\n\nhello()' }
    ];
    const saved = new Map();
    function switchFile(index, focus) {
      if (index === language) return;
      saved.set(language, { text:input.value, first:input.selectionStart, last:input.selectionEnd, x:input.scrollLeft, y:input.scrollTop });
      language = index;
      const sample = samples[index];
      const active = tabs[index];
      tabs.forEach((tab, i) => {
        tab.setAttribute('aria-selected', String(i === index));
        tab.tabIndex = i === index ? 0 : -1;
      });
      if (focus) active.focus({preventScroll:true});
      input.setAttribute('aria-label', 'Editable ' + sample.label + ' typing sample');
      get('sample-editor').setAttribute('aria-labelledby', active.id);
      const old = saved.get(index);
      if (old) {
        input.value = old.text;
        input.setSelectionRange(old.first,old.last);
        input.scrollTo(old.x,old.y);
        parse();
        resize();
      } else {
        reset();
      }
      if (!motion.matches) highlight.parentElement.animate?.(
        [{opacity:.4,translate:'0 4px'},{opacity:1,translate:'0 0'}],{duration:245,easing:'cubic-bezier(.22,1,.36,1)'}
      );
      message(sample.label);
    }
    tabs.forEach((tab,index) => {
      tab.addEventListener('click', () => switchFile(index,false));
      tab.addEventListener('keydown', event => {
        const adjacent = moveIndex(event, language, tabs.length);
        if (adjacent === null) return;
        event.preventDefault();
        switchFile(adjacent,true);
      });
    });

    // The decorative keycaps mirror this specific textarea only.
    const caps = new Map(all('.cap').map(node => [node.dataset.letter, node]));
    const effects = new Map();
    let shift = false;
    function press(key) {
      const node = caps.get(key.toUpperCase());
      if (!node) return;
      clearTimeout(effects.get(node));
      node.classList.add('active');
      effects.set(node, setTimeout(() => {
        node.classList.remove('active');
        effects.delete(node);
      }, 180));
    }
    input.addEventListener('keydown', e => press(e.key));
    input.addEventListener('beforeinput', e => {
      if (e.data && e.data.length === 1) press(e.data);
    });
    const deck = document.querySelector('.key-bank');
    deck.addEventListener('pointerdown', e => {
      if (e.button !== 0 || !e.target.closest('.cap')) return;
      if (e.pointerType === 'mouse') e.preventDefault();
    });
    deck.addEventListener('click', e => {
      const node = e.target.closest('.cap');
      if (!node) return;
      const key = node.dataset.letter;
      press(key);
      if (key === 'SHIFT') {
        shift = !shift;
        node.classList.toggle('locked', shift);
        return;
      }
      if (key === 'CONTROL' || key === 'META' || key === 'ALT') {
        focus();
        return;
      }
      const text = key === 'BACKSPACE' ? '' : key === 'ENTER' ? '\n' : key === 'TAB' ? '    ' :
        shift ? key : key.toLowerCase();
      let from = input.selectionStart;
      const end = input.selectionEnd;
      if (key === 'BACKSPACE' && from === end && end !== 0) {
        const before = input.value.slice(0, from);
        if (typeof Intl.Segmenter === 'function') {
          from = new Intl.Segmenter().segment(before).containing(from - 1).index;
        } else {
          from -= Array.from(before).pop().length;
        }
      }
      if (input.value.length + text.length - (end - from) > input.maxLength) return;
      input.setRangeText(text, from, end, 'end');
      if (!handheld) input.focus({preventScroll:true});
      shift = false;
      caps.get('SHIFT').classList.remove('locked');
      input.dispatchEvent(new Event('input',{bubbles:true}));
    });
    let animating = !motion.matches;
    let lineHeight, padding, previous, timer;
    function setMotion(value) {
      animating = value;
      toggle.setAttribute('aria-checked', String(value));
      cursor.getAnimations().forEach(a => a.cancel());
      ink.getAnimations().forEach(a => a.cancel());
    }
    toggle.addEventListener('click', () => setMotion(!animating));
    motion.addEventListener('change', () => setMotion(!motion.matches));
    setMotion(animating);
    function message(text) {
      clearTimeout(timer);
      feedback.textContent = text;
      description.textContent = text;
      timer = setTimeout(() => {
        feedback.textContent = '';
        description.textContent = status;
        copy.classList.remove('copied');
      }, 1800);
    }
    function parse() {
      const code = input.value;
      const pattern = /(?:\/\/|#)[^\n]*|"(?:\\.|[^"\n\\])*"?|'(?:\\.|[^'\n\\])*'?|\b(?:fn|def|function|var|class|type|async|await|for|in|let|mut|if|else|use|mod|pub|return|match|impl|struct|enum|const|while|loop|as|break|continue)\b|\b(?:true|false|\d+(?:\.\d+)?)\b|\b[a-zA-Z_]\w*!?(?=\()/g;
      let offset = 0;
      const fragment = document.createDocumentFragment();
      for (const match of code.matchAll(pattern)) {
        const token = match[0];
        const node = document.createElement('span');
        node.textContent = token;
        node.className = token.startsWith('//') || token.startsWith('#') ? 'comment' : /^['"]/.test(token) ? 'str' :
          /^(\d|true|false)/.test(token) ? 'literal' :
          code[match.index + token.length] === '(' ? 'fn' : 'keyword';
        fragment.append(code.slice(offset, match.index), node);
        offset = match.index + token.length;
      }
      fragment.append(code.slice(offset));
      highlight.replaceChildren(fragment);
      gutter.textContent = code.split('\n').map((_, i) => String(i + 1)).join('\n');
    }
    // A hidden inline probe inherits the exact font, tab stops, glyph
    // fallback and fractional widths of the textarea on this device.
    const probe = document.createElement('span');
    probe.className = 'measure';
    highlight.parentElement.append(probe);
    function translate(x, y) { return 'translate(' + x + 'px, ' + y + 'px)'; }
    function align(animated = false) {
      const x = -input.scrollLeft;
      const y = padding - input.scrollTop;
      gutter.style.transform = translate(0, y);
      highlight.style.transform = translate(x, y);
      const offset = input.selectionDirection === 'backward' ? input.selectionStart : input.selectionEnd;
      const before = input.value.slice(0, offset);
      const row = before.split('\n').length - 1;
      const coords = 'Ln ' + (row + 1) + ', Col ' + (offset - before.lastIndexOf('\n'));
      if (get('demo-position').textContent !== coords) get('demo-position').textContent = coords;
      probe.textContent = before.slice(before.lastIndexOf('\n') + 1);
      const left = probe.getBoundingClientRect().width + x;
      const top = y + row * lineHeight;
      const selection = input.selectionStart !== input.selectionEnd;
      cursor.classList.toggle('selecting', selection);
      line.style.transform = translate(0, top);
      const target = translate(left, top);
      cursor.style.transform = target;
      if (animated && animating && !selection && previous?.top === top && previous.left !== left &&
          Math.abs(previous.left - left) < 110) {
        const from = translate(previous.left, top);
        // Same 8/120 s glide and 12/120 s afterglow as the native caret.
        cursor.animate([{ transform: from }, { transform: target }], {
          duration: 1000 * 8 / 120, easing: 'cubic-bezier(.33,1,.67,1)'
        });
        if (previous.left < left) {
          ink.style.transform = from;
          ink.animate([{ opacity: .8 }, { opacity: 0 }], { duration: 100 });
        }
      }
      previous = { left, top };
    }
    function resize() {
      const style = getComputedStyle(input);
      padding = parseFloat(style.paddingTop);
      lineHeight = parseFloat(style.lineHeight);
      align();
    }
    function reset() {
      input.value = samples[language].source;
      const start = input.value.indexOf('Oxide') + 5;
      input.setSelectionRange(start, start);
      input.scrollTo(0, 0);
      parse();
      resize();
    }
    function focus() {
      input.focus({ preventScroll: true });
      demo.scrollIntoView({ block: 'nearest' });
      align();
    }
    get('try-typing').addEventListener('click', focus);
    demo.querySelector('[data-action="reset"]').addEventListener('click', () => {
      reset();
      focus();
      message('Sample reset');
    });
    copy.addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(input.value);
        copy.classList.add('copied');
        message('Copied');
      } catch {
        input.focus();
        input.select();
        message(handheld ? 'Choose Copy' : 'Press ' + (isApple ? '⌘ C' : 'Ctrl C'));
      }
    });
    input.addEventListener('input', () => { parse(); align(true); });
    input.addEventListener('scroll', () => align(), { passive: true });
    input.addEventListener('selectionchange', () => align(true));
    document.addEventListener('selectionchange', () => {
      if (document.activeElement === input) align(true);
    });
    input.addEventListener('focus', () => align());
    input.addEventListener('keyup', () => align(true));
    input.addEventListener('pointerup', () => align());
    window.addEventListener('resize', resize);
    demo.classList.add('enhanced');
    reset();
    document.fonts.ready.then(resize);
  }
  document.documentElement.classList.add('ready');
  commandSearch();
  typingSample();
  lightMap();
})();
