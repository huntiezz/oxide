#!/usr/bin/env python3
"""Build a static, searchable mirror of Oxide's Mintlify guides for our website.

Run with Python 3.11+ and mistune==3.4.0 installed in your documentation env.
Only the small MDX vocabulary used in these guides is accepted. No JSX runs.
"""
from pathlib import Path
from html import escape, unescape
import json
import re
import textwrap

import mistune

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs"
SITE = ROOT / "site"
if not SITE.exists():
    SITE = ROOT.parent / "site"
if not (SITE / "index.html").is_file():
    raise RuntimeError("The Oxide website must be present in site/")
CONFIG = json.loads((DOCS / 'docs.json').read_text(encoding="utf-8"))
GROUPS = CONFIG["navigation"]["groups"]
PAGES = {}
BASE = 'https://oxide-editor.vercel.app'
REPO = 'https://github.com/huntiezz/oxide'
SITE_DIR = SITE / "docs"
SITE_DIR.mkdir(exist_ok=True)
for group in GROUPS:
    for slug in group["pages"]:
        if slug in PAGES or not re.fullmatch(r"[a-z0-9-]+", slug):
            raise ValueError(f"Invalid or duplicate page {slug}")
        mdx = (DOCS / f"{slug}.mdx").read_text(encoding="utf-8")
        _, fields, body = mdx.split('---\n', 2)
        attrs = {key: json.loads(value) for key,value in re.findall(r'^(\w+): (".*")$', fields, re.M)}
        PAGES[slug] = {**attrs, "body": body, "group": group["group"]}

def page_path(slug):
    if slug not in PAGES:
        raise ValueError(f'Undocumented page /{slug}')
    return "/docs" if slug=="index" else f"/docs/{slug}"

def slugify(txt):
    return re.sub(r'[^a-z0-9]+','-',unescape(re.sub('<[^>]*>','',txt)).lower()).strip('-')

class Renderer(mistune.HTMLRenderer):
    def __init__(self):
        super().__init__(escape=True)
        self.headings=[]

    def heading(self, text, level, **attrs):
        key=slugify(text)
        if key in {k for k,_ in self.headings}:
            raise ValueError("Duplicated heading " + text)
        self.headings.append((key,text))
        return f'<h{level} id="{key}"><a href="#{key}">{text}</a></h{level}>'

    def link(self,text,url,title=None):
        if url.startswith("/"):
            slug,_,fragment=url[1:].partition('#')
            url=page_path(slug)+('#'+fragment if fragment else '')
        if not url.startswith(('https://','/docs','#')):
            raise ValueError('Unsupported URL '+url)
        return super().link(text,url,title)

    def table(self, text):
        return f'<div class="table-wrap" tabindex="0"><table>{text}</table></div>'

    def block_code(self, code, info=None):
        kind,_,name=(info or '').partition(' ')
        label=escape(name or kind or "Text")
        return (f'<div class="block-code"><div class="code-head"><span>{label}</span>'
                '<button type="button" class="copy" aria-live="polite" hidden>Copy</button></div>'
                f'<pre tabindex="0"><code>{escape(code.rstrip())}</code></pre></div>')

def render(body):
    renderer=Renderer()
    markdown=mistune.create_markdown(renderer=renderer, plugins=['table'])
    result=[]
    stack=[]
    buffer=[]
    fence=False
    def flush():
        part=textwrap.dedent('\n'.join(buffer)).strip('\n ')
        if part:
            result.append(markdown(part))
        buffer.clear()

    for line in body.splitlines():
        stripped=line.strip()
        if stripped.startswith('```'):fence=not fence
        tag=None if fence else re.fullmatch(r'<(/?)(\w+)([^>]*)>',stripped)
        if not tag:
            buffer.append(line)
            continue
        flush()
        closing,kind,fields=tag.groups()
        if closing:
            expected,end=stack.pop()
            if expected!=kind:raise ValueError(f'Unexpected </{kind}>')
            result.append(end)
            continue
        attr={k:escape(v) for k,v in re.findall(r'(\w+)="([^"]*)"',fields)}
        if kind=='img':
            p=attr['src'].removeprefix('/images/')
            if not re.fullmatch('[a-z-]+[.]webp',p) or not (SITE/'assets'/'previews'/p).exists():
                raise ValueError(p)
            result.append(f'<img src="/assets/previews/{p}" alt="{attr["alt"]}" width="1440" height="900" loading="lazy">')
            continue
        if kind=='Card':
            result.append(f'<a class="doc-card" href="{page_path(attr["href"].strip("/"))}"><b>{attr["title"]}</b>')
            end='</a>'
        elif kind=='Frame':
            result.append('<figure>')
            end=f'<figcaption>{attr["caption"]}</figcaption></figure>'
        elif kind=='Step':
            result.append(f'<section class="step"><h3>{attr["title"]}</h3>')
            end='</section>'
        elif kind in ('Note','Tip','Warning'):
            result.append(f'<aside class="callout {kind.lower()}"><b>{kind}</b>')
            end='</aside>'
        elif kind=='Tab':
            result.append(f'<section class="tab-pane" data-tab="{attr["title"]}"><h3>{attr["title"]}</h3>')
            end='</section>'
        elif kind=='Accordion':
            result.append(f'<details><summary>{attr["title"]}</summary>')
            end='</details>'
        elif kind=='Update':
            result.append(f'<section class="release-history"><h2>Oxide {attr["label"]}</h2><p>{attr["description"]}</p>')
            end='</section>'
        elif kind in ('Tabs','CardGroup','AccordionGroup','Steps','CodeGroup'):
            result.append(f'<div class="group-{kind.lower()}">')
            end='</div>'
        else:
            raise ValueError('Unsupported docs component '+kind)
        stack.append((kind,end))
    flush()
    if stack or fence:raise ValueError("Unclosed component or code block")
    return '\n'.join(result),renderer.headings

def nav(current):
    out=[]
    for group in GROUPS:
        out.append(f'<section><h2>{escape(group["group"])}</h2>')
        for page in group['pages']:
            title=escape(PAGES[page]['title'])
            attr=' aria-current="page"' if page==current else ''
            out.append(f'<a href="{page_path(page)}"{attr}>{title}</a>')
        out.append('</section>')
    return '\n'.join(out)

def pager(slug):
    keys=list(PAGES)
    ix=keys.index(slug)
    links=[]
    for direction,caption in ((-1,'← Previous'),(1,'Next →')):
        if 0<=ix+direction<len(keys):
            page=keys[ix+direction]
            title=escape(PAGES[page]['title'])
            links.append(f'<a href="{page_path(page)}"><small>{caption}</small>{title}</a>')
        else:links.append('<span></span>')
    return ''.join(links)

def generate(slug, item):
    article,headings=render(item['body'])
    title=escape(item['title'])
    group=escape(item['group'])
    description=escape(item['description'])
    content_nav=''.join(f'<a href="#{key}">{text}</a>' for key,text in headings)
    edit=f'{REPO}/edit/main/docs/{slug}.mdx'
    table='<h3>On this page</h3>' + content_nav if content_nav else ''
    page=f'''<!doctype html>
<html lang="en" class="guide">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="theme-color" content="#0a0a0b">
  <title>{title} · Oxide Docs</title>
  <meta name="description" content="{description}">
  <link rel="canonical" href="{BASE}{page_path(slug)}">
  <link rel="icon" type="image/svg+xml" href="/assets/oxide.svg">
  <link rel="preload" href="/assets/fonts/geist.woff2" as="font" type="font/woff2" crossorigin>
  <link rel="stylesheet" href="/style.css">
  <link rel="stylesheet" href="/assets/docs.css">
  <script defer src="/assets/docs.js"></script>
</head>
<body>
  <a href="#article" class="skip">Skip to content</a>
  <header class="doc-top"><div>
    <a class="brand" href="/" aria-label="Oxide home"><img src="/assets/oxide.svg" width="28" height="28" alt=""><img class="wordmark" src="/assets/wordmark.svg" width="286" height="84" alt="Oxide"></a>
    <a class="docs-link" href="/docs">Docs</a>
    <button class="doc-find" hidden aria-label="Search documentation" aria-controls="doc-palette" aria-haspopup="dialog">
      <svg viewBox="0 0 24 24" class="icon" aria-hidden="true"><circle cx="10.5" cy="10.5" r="7"/><path d="m16 16 5 5"/></svg><span>Search guides</span><kbd>/</kbd>
    </button>
    <a class="source" href="{REPO}"><img width="18" height="18" class="os-icon" src="/assets/github.svg" alt="">GitHub</a>
    <a class="button nav-download" href="/#download">Get Oxide</a>
  </div></header>
  <div class="guide-grid">
    <details class="contents" open>
      <summary>Browse guides</summary>
      <nav aria-label="Documentation">{nav(slug)}</nav>
    </details>
    <main id="article">
      <a class="guide-section" href="/docs">Docs</a><span class="division">/</span><span class="guide-section">{group}</span>
      <h1>{title}</h1><p class="deck">{description}</p>
      <article>{article}</article>
      <div class="doc-source"><a href="{edit}">Edit this page on GitHub ↗</a></div>
      <nav class="pager" aria-label="Other pages">{pager(slug)}</nav>
    </main>
    <aside class="guide-local"><nav aria-label="On this page">{table}</nav>
      <a href="{REPO}/issues">Report an issue ↗</a>
    </aside>
  </div>
  <dialog id="doc-palette" aria-label="Search guides">
    <div><input type="search" aria-label="Search text" autocomplete="off" placeholder="Find a guide or a command…"><button type="button" aria-label="Close search">Esc</button></div>
    <nav aria-label="Search results"></nav>
  </dialog>
</body>
</html>
'''
    file=SITE/'docs.html' if slug=='index' else SITE_DIR/f'{slug}.html'
    file.write_text(page,encoding='utf-8',newline='\n')
    plain=' '.join(unescape(re.sub('<[^>]*>',' ',article)).split())
    return {"title":item['title'],"group":item['group'],"url":page_path(slug),"text":item['description']+" "+plain}

def main():
    pages=[generate(slug,item) for slug,item in PAGES.items()]
    (SITE/'assets'/'docs-index.json').write_text(json.dumps(pages,ensure_ascii=False,indent=2)+'\n',encoding='utf-8',newline='\n')
    urls=[BASE + '/']+[BASE+p['url'] for p in pages]
    sitemap='<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n'
    sitemap+=''.join(f'  <url><loc>{url}</loc></url>\n' for url in urls)+'</urlset>\n'
    (SITE/'sitemap.xml').write_text(sitemap,encoding='utf-8',newline='\n')
    print(f'Generated {len(pages)} static pages and their local search index.')

if __name__=="__main__":
    main()

