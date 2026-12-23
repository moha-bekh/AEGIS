#!/usr/bin/env python3
"""Turn docs/site/aegis-site.html into site/index.html of the deployed copy (devutils-org/aegis-site).

Same document the artifact serves, with the artifact skeleton taken from the current deployed index,
self-hosted React/htm (/vendor) and Geist fonts (/fonts), favicon /favicon.svg. Checked byte for byte
against the first export (artifact 1796402280-ee1d). Then run scripts/csp.py in that repo.

Audience measurement, the same as devutils-org.com: right after <meta charset>, the synchronous
https://devutils-org.com/du-tags.js (Consent Mode v2 denied by default, GTM, then the consent banner);
each footer gains the privacy page link and the "Cookie settings" link that reopens the banner.

    python3 docs/site/tools/to-deploy.py docs/site/aegis-site.html <clone>/site/index.html <clone>/site/index.html
"""
import re,sys
src,dep,out=sys.argv[1:4]
a=open(src).read(); d=open(dep).read()
prefix=d[:d.find('<title>')]
L=a.split('\n')
L=[l for l in L if not l.startswith('<meta name="claude:viewport-fit-sides"') and not l.startswith('<link rel="apple-touch-icon"')]
L=['<link rel="icon" type="image/svg+xml" href="/favicon.svg">' if l.startswith('<link rel="icon" type="image/png"') else l for l in L]
L=['' if l.startswith('<link rel="preconnect" href="https://fonts.googleapis.com"') else l for l in L]
L=['<link rel="stylesheet" href="/fonts/fonts.css">' if l.startswith('<link rel="stylesheet" href="https://fonts.googleapis.com') else l for l in L]
rep={'https://cdnjs.cloudflare.com/ajax/libs/react/18.3.1/umd/react.production.min.js':'/vendor/react.production.min.js',
'https://cdnjs.cloudflare.com/ajax/libs/react-dom/18.3.1/umd/react-dom.production.min.js':'/vendor/react-dom.production.min.js',
'https://cdn.jsdelivr.net/npm/htm@3.1.1/dist/htm.umd.js':'/vendor/htm.umd.js'}
t='\n'.join(L)
for k,v in rep.items(): t=t.replace(f'<script src="{k}"></script>',f'<script src="{v}"></script>')
t=prefix+t.rstrip('\n')+'\n\n</body></html>'
if not d.endswith('\n') : pass
TAGS='<script src="https://devutils-org.com/du-tags.js"></script>'
if TAGS not in t: t=t.replace('<meta charset=utf8>','<meta charset=utf8>'+TAGS,1)
LEGAL={'All sources':'<p class="du-legal"><a href="https://devutils-org.com/privacy/">Privacy &amp; cookies</a> · <a href="#cookies" data-consent-open>Cookie settings</a></p>',
'Toutes les sources':'<p class="du-legal"><a href="https://devutils-org.com/fr/privacy/">Confidentialité</a> · <a href="#cookies" data-consent-open>Gérer les cookies</a></p>'}
for k,v in LEGAL.items():
  i=t.index('<summary>'+k+'</summary>'); j=t.index('</footer>',i)
  if v not in t[i:j]: t=t[:j]+v+t[j:]
assert t.count(TAGS)==1 and all(t.count(v)==1 for v in LEGAL.values()), 'measurement block or footer links missing'
open(out,'w').write(t)
bad=re.findall(r'https://(?:cdnjs|cdn\.jsdelivr|unpkg|fonts\.g)[^"\' )]*',t)
print('remaining third-party refs:',sorted(set(bad))[:5])
