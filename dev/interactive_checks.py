"""Independent selectors and rank oracle for the declared interactive trial."""
import copy,json

def require(ok,message):
 if not ok:raise ValueError(message)

def role(message,primary,secondary,roots,since,until,size):
 require(type(message) is list and len(message)==3 and message[0]=='REQ','one filter per REQ')
 require(type(message[1]) is str and 1<=len(message[1])<=64,'request identity')
 q=message[2];require(type(q) is dict,'filter object')
 require(type(q.get('kinds')) is list and len(q['kinds'])==1 and type(q['kinds'][0]) is int,'strict kind type')
 require(type(q.get('limit')) is int,'strict limit type')
 if '#e' in q:
  require(set(q)=={'#e','kinds','limit'} and q['kinds']==[1] and q['limit']==50,'thread scope')
  require(type(q['#e']) is list and len(q['#e'])==1 and q['#e'][0] in roots,'known verified root only')
  return 'thread:'+q['#e'][0]
 require(type(q.get('authors')) is list and len(q['authors'])==1 and type(q['authors'][0]) is str,'one author')
 if 'since' in q or 'until' in q:
  require(set(q)=={'authors','kinds','limit','since','until'},'history keys')
  require(q['authors']==[primary] and q['kinds']==[1] and q['limit']==size,'history identity')
  require(type(q['since']) is int and type(q['until']) is int and q['since']==since and since<=q['until']<=until,'history original grant')
  return 'history'
 require(set(q)=={'authors','kinds','limit'},'live/profile keys')
 canonical=lambda v:json.dumps(v,sort_keys=True,allow_nan=False)
 for name,author,kind,bound in [('feed',primary,1,50),('profile',primary,0,1),('secondary',secondary,1,50)]:
  if author is not None and canonical(q)==canonical(dict(authors=[author],kinds=[kind],limit=bound)):return name
 raise ValueError('unconfigured live/profile scope')

def ordered(rows,author):
 values=[r for r in rows if r['pubkey']==author and r['kind']==1]
 require(len({r['id'] for r in values})==len(values),'duplicate fixture ID')
 return sorted(values,key=lambda r:(-r['created_at'],r['id']))

def controls():
 args=('a'*64,'b'*64,{'c'*64},100,200,5)
 queries=[dict(authors=[args[0]],kinds=[1],limit=50),dict(authors=[args[1]],kinds=[1],limit=50),dict(authors=[args[0]],kinds=[0],limit=1),dict(authors=[args[0]],kinds=[1],limit=5,since=100,until=200),{'#e':['c'*64],'kinds':[1],'limit':50}]
 count=0
 for q in queries:
  valid=['REQ','valid',q];role(valid,*args)
  mutations=[]
  extra=copy.deepcopy(valid);extra.append({});mutations.append(extra)
  for field in ('limit','kinds','since','until'):
   if field not in q:continue
   for scalar in (True,float(q[field][0] if field=='kinds' else q[field]),'1'):
    m=copy.deepcopy(valid);m[2][field]=[scalar] if field=='kinds' else scalar;mutations.append(m)
  for field,value in [('extra',1),('authors',['d'*64])]:
   m=copy.deepcopy(valid);m[2][field]=value;mutations.append(m)
  for m in mutations:
   try:role(m,*args)
   except ValueError:count+=1
   else:raise AssertionError('altered selector accepted')
 return count

from pathlib import Path
import hashlib
from terminal_vt import require as frame_require
from scroll_checks import reverse_selected
ROOT = Path(__file__).resolve().parent

def fixture_rows():
 path=ROOT/'fixtures/pages.jsonl';manifest=json.loads(path.with_name('pages-manifest.json').read_text());frame_require(hashlib.sha256(path.read_bytes()).hexdigest()==manifest['sha256'],'interactive signed fixture hash')
 values=[json.loads(x) for x in path.read_text().splitlines()]
 primary=sorted([e for e in values if e['content'].startswith('PAGE_AUTHOR_1') and int(e['content'][-3:])<120],key=lambda e:(-e['created_at'],e['id']))
 secondary=sorted([e for e in values if e['content'].startswith('PAGE_AUTHOR_2') and int(e['content'][-3:])<4],key=lambda e:(-e['created_at'],e['id']))
 get=lambda text:next(e for e in values if e['content']==text)
 return primary,secondary,get


def selected(screen,event):return 'selected '+event['id'][:12] in screen.row_text(screen.grid[1])


def secondary_identity(screen,events,author):
 frame_require('secondary author '+author[:12] in screen.row_text(screen.grid[0]),'secondary title identity')
 frame_require('X6_PROFILE_NEW' not in screen.text(),'secondary borrowed primary profile')
 visible=[e for e in events if e['content'] in screen.text()]
 frame_require(bool(visible),'secondary content absent')
 for e in visible:
  if e['content'] not in screen.text():continue
  line,_=screen.token(e['content']);frame_require(line>1,'secondary content lacks metadata')
  metadata=screen.row_text(screen.grid[line-1]);frame_require('by '+e['pubkey'][:12] in metadata and 'unix '+str(e['created_at']) in metadata,'secondary author/time metadata mismatch')
 reverse_selected(screen)
