"""PTY acceptance for explicit secondary demand and bounded manual history."""
from pathlib import Path
import asyncio
import json, sys, struct, hashlib, re
from layout_oracle import reading_offset
import thread_acceptance as ta
from history_checks import close_peers, receipt
from history_acceptance import retired
from terminal_vt import require
from layout_oracle import AUTHOR_HELP, MANUAL_HELP, SECONDARY_HELP, THREAD_HELP
from layout_oracle import last_row_ready, full_note_ready, warning_ready
from scroll_checks import reverse_selected
from interactive_checks import role, controls, fixture_rows, selected, secondary_identity
ROOT = Path(__file__).resolve().parent

async def unconfigured(image,out):
 p,s,get=fixture_rows();b=ta.load_bundle();b['root']=p[0];b['author']=p[0]['pubkey'];out.mkdir();cache=out/'cache.jsonl';cache.write_text(''.join(json.dumps(e)+'\n' for e in p))
 async with ta.ThreadCase([image],out/'pty',cache,b) as c:
  await c.ready([p[0]['content']]);await c.wait(lambda:last_row_ready(c.tty.screen),'initial unconfigured frame')
  c.tty.send(b'ahj');await c.wait(lambda:last_row_ready(c.tty.screen) and selected(c.tty.screen,p[1]),'input barrier after unconfigured author/history keys')
  require('verified feed' in c.tty.screen.text() and 'secondary author' not in c.tty.screen.text(),'unconfigured author created view')
  require(len(c.relay.requests)==2,'unconfigured key created demand');await c.finish()
 require(not c.relay.errors and not c.relay.tasks and not c.relay.retiring and c.sentinel.contacts==0,'unconfigured cleanup')


async def lifecycle(image,out):
 controls();p,s,get=fixture_rows();b=ta.load_bundle();b['root']=p[0];b['author']=p[0]['pubkey'];out.mkdir()
 cache=out/'cache.jsonl';cache.write_text(''.join(json.dumps(e)+'\n' for e in p+s))
 old=ta.request_role;ta.request_role=lambda message,bundle:role(message,b['author'],s[0]['pubkey'],{p[0]['id'],s[0]['id']},1700004000,1700004039,5)
 try:
  async with ta.ThreadCase([image,'--secondary-author',s[0]['pubkey'],'--reconnect-attempts','1'],out/'pty',cache,b) as c:
   stale=get('PAGE_AUTHOR_2_NOTE_006');during=get('PAGE_AUTHOR_2_NOTE_005');after=get('PAGE_AUTHOR_2_NOTE_007');fresh=get('PAGE_AUTHOR_1_NOTE_120');barrier=get('PAGE_AUTHOR_1_NOTE_121');c.forbidden+=(stale['content'],)
   await c.ready([p[0]['content']]);await c.wait(lambda:last_row_ready(c.tty.screen, AUTHOR_HELP),'initial primary full frame')
   require(c.relay.by_role('secondary') is None,'configured author followed before explicit key')
   meta_path=ROOT/'fixtures/x6-profiles.json';manifest=json.loads(meta_path.with_name('x6-profiles-manifest.json').read_text());require(hashlib.sha256(meta_path.read_bytes()).hexdigest()==manifest['sha256'],'profile fixture identity')
   metadata=json.loads(meta_path.read_text())['newer'];require(metadata['pubkey']==b['author'],'primary signed profile author')
   await c.relay.deliver('profile','EVENT',metadata);await c.relay.deliver('profile','EOSE')
   await c.wait(lambda:last_row_ready(c.tty.screen, AUTHOR_HELP) and r'X6_PROFILE_NEW\u{1b}[2J' in c.tty.screen.text(),'verified primary name before opening another author')
   c.tty.send(b'a');await c.wait(lambda:last_row_ready(c.tty.screen, SECONDARY_HELP) and c.relay.by_role('secondary') and selected(c.tty.screen,s[0]) and s[0]['content'] in c.tty.screen.text(),'explicit cached secondary')
   secondary_identity(c.tty.screen,s,s[0]['pubkey']);old_secondary=c.relay.by_role('secondary')[1]
   await c.relay.deliver('secondary','EVENT',during)
   await c.wait(lambda:last_row_ready(c.tty.screen, SECONDARY_HELP) and during['content'] in c.tty.screen.text(),'real secondary progress')
   require(ta.primary_new(c.tty.screen.text())==0,'secondary arrival became primary progress')
   await c.relay.deliver('feed','EVENT',fresh)
   await c.wait(lambda:last_row_ready(c.tty.screen, SECONDARY_HELP) and ta.primary_progress(c.tty.screen.text(),1),'fresh primary while secondary stays visible')
   require(selected(c.tty.screen,s[0]),'primary arrival changed secondary selection');secondary_identity(c.tty.screen,s+[during],s[0]['pubkey'])
   c.tty.send(b'b')
   await c.wait(lambda:last_row_ready(c.tty.screen, AUTHOR_HELP) and old_secondary in c.relay.closes and 'verified feed' in c.tty.screen.text() and fresh['content'] in c.tty.screen.text() and selected(c.tty.screen,p[0]),'secondary closed with primary page/selection intact')
   old_feed=c.relay.by_role('feed')[1];await c.relay.by_role('feed')[0].frame(struct.pack('!H',1012),opcode=8)
   await c.wait(lambda:last_row_ready(c.tty.screen, AUTHOR_HELP) and c.relay.contacts==2 and c.relay.by_role('feed')[1]!=old_feed and 'reconnect used 1/1' in c.tty.screen.text(),'new primary connection and retry outcome')
   require(list(c.relay.roles.values()).count('secondary')==1,'closed secondary retried on primary reconnect')
   ws,_=c.relay.by_role('feed');message=['EVENT',old_secondary,stale];c.relay.events.append(('out',message));await asyncio.wait_for(ws.send(message),2)
   await c.relay.deliver('feed','EVENT',barrier)
   await c.wait(lambda:last_row_ready(c.tty.screen, AUTHOR_HELP) and barrier['content'] in c.tty.screen.text() and selected(c.tty.screen,p[0]),'distinct primary barrier after stale old-ID injection')
   c.tty.send(b'a');reopened=sorted(s+[during],key=lambda e:(-e['created_at'],e['id']))[0]
   await c.wait(lambda:last_row_ready(c.tty.screen, SECONDARY_HELP) and c.relay.by_role('secondary')[1]!=old_secondary and selected(c.tty.screen,reopened),'new explicit secondary generation')
   require(list(c.relay.roles.values()).count('secondary')==2,'secondary open count')
   secondary_identity(c.tty.screen,s+[during],s[0]['pubkey'])
   require('primary live' in c.tty.screen.text(),'primary reconnect scope ambiguous in secondary view')
   await c.relay.deliver('secondary','EVENT',after)
   await c.wait(lambda:last_row_ready(c.tty.screen, SECONDARY_HELP) and after['content'] in c.tty.screen.text() and selected(c.tty.screen,reopened),'new-generation secondary frame after old-ID barrier')
   secondary_identity(c.tty.screen,s+[during,after],s[0]['pubkey'])
   c.tty.send(b'v');await c.wait(lambda:full_note_ready(c.tty.screen),'secondary full-note view')
   c.tty.send(b'b');await c.wait(lambda:last_row_ready(c.tty.screen, SECONDARY_HELP) and 'secondary author' in c.tty.screen.text(),'back first leaves full note')
   second_id=c.relay.by_role('secondary')[1];c.tty.send(b'b')
   await c.wait(lambda:last_row_ready(c.tty.screen, AUTHOR_HELP) and second_id in c.relay.closes and selected(c.tty.screen,p[0]) and 'verified feed' in c.tty.screen.text(),'second close preserves primary selection')
   await c.finish()
  require(c.relay.contacts==2 and not c.relay.active and not c.relay.tasks and not c.relay.retiring and not c.relay.errors,'secondary final source retirement')
  require(c.sentinel.contacts==0 and not c.sentinel.active and not c.sentinel.errors,'secondary hint scope')
  require(list(c.relay.roles.values()).count('feed')==2 and list(c.relay.roles.values()).count('profile')==1 and list(c.relay.roles.values()).count('secondary')==2 and len(c.relay.requests)==5,'final exact lifecycle roles')
  (out/'result.json').write_text(json.dumps({'case':'secondary-lifecycle','passed':True,'injected_old_id':old_secondary,'new_primary_id':c.relay.by_role('feed')[1]})+'\n')
 finally:ta.request_role=old


async def interrupted_secondary(image, out):
    primary, secondary, _ = fixture_rows()
    bundle = ta.load_bundle()
    author = primary[0]['pubkey']
    note = secondary[0]
    bundle.update(root=primary[0], author=author)
    out.mkdir()
    cache = out / 'cache.jsonl'
    cache.write_text(''.join(json.dumps(e) + '\n' for e in primary + secondary))
    previous = ta.request_role
    ta.request_role = lambda msg, _: role(msg, author, note['pubkey'], set(), 1700004000, 1700004039, 5)
    try:
        command = [image, '--secondary-author', note['pubkey'], '--reconnect-attempts', '1']
        async with ta.ThreadCase(command, out / 'pty', cache, bundle) as c:
            screen = c.tty.screen
            await c.ready([primary[0]['content']])
            await c.relay.deliver('profile', 'EOSE')
            c.tty.send(b'a')
            await c.wait(lambda: last_row_ready(screen, SECONDARY_HELP) and c.relay.by_role('secondary')
                         and selected(screen, note), 'explicit secondary')
            ws, old = c.relay.by_role('feed')
            await ws.frame(struct.pack('!H', 1012), opcode=8)

            def warning():
                return screen.row_text(screen.grid[-3]).rstrip()

            await c.wait(lambda: c.relay.contacts == 2 and c.relay.by_role('feed')[1] != old
                         and last_row_ready(screen, SECONDARY_HELP) and 'primary live' in warning()
                         and 'secondary source interrupted' in warning(), 'interrupted secondary')
            require('last source ' + c.relay.url in warning(), 'wide primary source')
            for cols, footer in [
                (80, 'q quit b back j/k move [/] pages t replies n nested g newest v full'),
                (34, 'q quit b back j/k move [/] pages'),
                (30, 'q quit b back j/k move'),
                (13, 'q quit'),
                (120, SECONDARY_HELP),
            ]:
                c.tty.resize(24 if cols >= 80 else 8, cols)
                await c.wait(lambda: screen.drawn_after_resize and last_row_ready(screen, footer),
                             f'secondary resize to {cols}')
                row = screen.row_text(screen.grid[2]).rstrip()
                require(dict(screen.grid[2][reading_offset(screen)].style).get('7'), 'lost selection')
                if cols >= 80:
                    require(all(part in warning() for part in ('coverage unresolved', 'primary live',
                            '1/1', 'secondary', 'interrupted')), 'clipped interruption')
                elif cols == 13:
                    require(warning() == '! unresolved', 'missing narrow warning')
                else:
                    digits = 8 if cols == 30 else 12
                    require(row == f"> by {note['pubkey'][:digits]} unix {note['created_at']}",
                            'incomplete timestamp or author')
            c.tty.send(b'b')
            await c.wait(lambda: last_row_ready(screen, AUTHOR_HELP) and selected(screen, primary[0]),
                         'primary selection after interruption')
            require('secondary' not in warning() and 'reconnect used 1/1' in warning(), 'stale warning')
            await c.finish()
        require(c.relay.contacts == 2 and not c.relay.active and not c.relay.tasks and
                not c.relay.retiring and not c.relay.errors, 'interrupted peer retirement')
        require(c.sentinel.contacts == 0 and not c.sentinel.active and not c.sentinel.errors, 'hint contact')
        require(sorted(c.relay.roles.values()) == ['feed', 'feed', 'profile', 'secondary'], 'unexpected retry')
    finally:
        ta.request_role = previous


def options(root, budget, deadline):
    return ['--history-manual', '--history-since', '1700004000',
            '--history-until', str(root['created_at']), '--history-page-size', '1',
            '--history-requests', str(budget), '--history-deadline-ms', str(deadline)]


def setup(out):
    primary, secondary, get = fixture_rows()
    bundle = ta.load_bundle()
    bundle['root'], bundle['author'] = primary[0], primary[0]['pubkey']
    out.mkdir()
    cache = out / 'cache.jsonl'
    cache.write_text(''.join(json.dumps(e) + '\n' for e in primary))
    return primary, get, bundle, cache


def history(peer):
    return [message for _, message in peer.requests if peer.roles[message[1]] == 'history']


def complete(case):
    return last_row_ready(case.tty.screen)


def primary_frame(case, event, count, expected=None):
    return last_row_ready(case.tty.screen, expected) and event['content'] in case.tty.screen.text() and bool(
        re.search(r'\b' + str(count) + r' new\b', case.tty.screen.row_text(case.tty.screen.grid[1])))


def selector(bundle):
    def classify(message, _):
        if 'since' in message[2]:
            query = message[2]
            # Primary overlap keeps the original lower bound; repair scopes one second.
            since = query['since']
            require(type(since) is int and since in (1700004000, bundle['root']['created_at']),
                    'manual history lower bound changed')
            return role(message, bundle['author'], None, {bundle['root']['id']},
                        since, bundle['root']['created_at'], 1)
        return role(message, bundle['author'], None, {bundle['root']['id']},
                    1700004000, bundle['root']['created_at'], 1)
    return classify


async def repair(image, out):
    primary, get, bundle, cache = setup(out)
    sibling = ta.ThreadRelay(bundle)
    old = ta.request_role
    ta.request_role = selector(bundle)
    try:
        await sibling.start()
        sibling.gate.set()
        case = ta.ThreadCase([image, '--relay', sibling.url] + options(primary[0], 3, 15000),
                             out / 'pty', cache, bundle)
        start = case.relay.start
        async def start_repair():
            await start()
            case.command += ['--repair-relay', case.relay.url]
        case.relay.start = start_repair
        async with case as c:
            await c.ready([primary[0]['content']])
            await c.wait(lambda: last_row_ready(c.tty.screen, MANUAL_HELP) and sibling.ready() and 'h next page' in c.tty.screen.text(),
                         'manual history ready without demand')
            require(not history(sibling) and not history(c.relay), 'history started before h')
            c.tty.send(b'h')
            await c.wait(lambda: len(history(sibling)) == 1, 'first explicitly authorized page')
            first = history(sibling)[0]
            require(first[2]['since'] == 1700004000 and first[2]['until'] == primary[0]['created_at'],
                    'first history bounds changed')
            # j supplies a frame barrier proving the busy h bytes were consumed before EOSE.
            c.tty.send(b'h' * 32 + b'j')
            await c.wait(lambda: complete(c) and selected(c.tty.screen, primary[1]),
                         'busy-key consumption barrier')
            await sibling.deliver('history', 'EVENT', primary[0])
            await sibling.deliver('history', 'EOSE')
            await c.wait(lambda: last_row_ready(c.tty.screen, MANUAL_HELP) and first[1] in sibling.closes and
                         'h next page' in c.tty.screen.text(), 'manual first page ended idle')
            await sibling.deliver('feed', 'EVENT', get('PAGE_AUTHOR_1_NOTE_120'))
            await c.wait(lambda: primary_frame(c, get('PAGE_AUTHOR_1_NOTE_120'), 1, MANUAL_HELP),
                         'fresh live barrier while manual history idle')
            require(len(history(sibling)) == 1 and not history(c.relay),
                    'busy h queued an unauthorized later page')
            c.tty.send(b'h')
            await c.wait(lambda: len(history(sibling)) == 2, 'second explicit inclusive page')
            second = history(sibling)[1]
            require(second[2]['until'] == primary[0]['created_at'], 'inclusive tie cursor changed')
            await sibling.deliver('history', 'EVENT', primary[0])
            await sibling.deliver('history', 'EOSE')
            await c.wait(lambda: len(history(c.relay)) == 1 and complete(c) and
                         'history pending' in c.tty.screen.text() and
                         '1 unresolved gaps' in c.tty.screen.text(),
                         'explicit same-second repair with persistent gap')
            repair_request = history(c.relay)[0]
            require(repair_request[2]['since'] == repair_request[2]['until'] == primary[0]['created_at'],
                    'repair broadened beyond one second')
            await c.relay.deliver('feed', 'EVENT', get('PAGE_AUTHOR_1_NOTE_121'))
            await c.wait(lambda: primary_frame(c, get('PAGE_AUTHOR_1_NOTE_121'), 2),
                         'distinct primary progress after repair admission')
            require(repair_request[1] not in c.relay.closes, 'repair prematurely retired')
            require(selected(c.tty.screen, primary[1]), 'live/manual work moved selection')
            c.tty.send(b'[')
            await c.wait(lambda: complete(c) and 'retained 51-100' in c.tty.screen.text()
                         and selected(c.tty.screen, primary[48]),
                         'retained page while repair pending')
            c.tty.resize(8, 13)
            await c.wait(lambda: c.tty.screen.drawn_after_resize and
                         warning_ready(c.tty.screen, '! unresolved'), 'narrow pending repair warning')
            require(any(line.startswith('>') for line in c.tty.screen.text().splitlines()),
                    'narrow manual history lost selection')
            (out / 'before-stop.json').write_text(json.dumps([receipt(p) for p in (sibling, c.relay)], indent=2) + '\n')
            await c.finish()
            await retired(sibling)
            require(not sibling.active and not sibling.errors, 'manual sibling not retired before cleanup')
    finally:
        ta.request_role = old
        await close_peers([(sibling, out / 'sibling.json')], sys.exception())
    for peer in (sibling, c.relay):
        require(peer.contacts == 1 and not peer.active and not peer.tasks and
                not peer.retiring and not peer.errors, 'manual final source retirement')
        require(len([q for _, q in peer.requests if 'since' not in q[2]]) == 2,
                'manual source gained non-history demand')
    require(c.sentinel.contacts == 0 and not c.sentinel.errors, 'manual unauthorized hint contact')
    (out / 'result.json').write_text(json.dumps({'case': 'manual-repair', 'passed': True}) + '\n')


async def terminal_budget(image, out, idle):
    primary, get, bundle, cache = setup(out)
    old = ta.request_role
    ta.request_role = selector(bundle)
    try:
        async with ta.ThreadCase([image] + options(primary[0], 1, 300 if idle else 15000),
                                 out / 'pty', cache, bundle) as c:
            await c.ready([primary[0]['content']])
            if not idle:
                await c.wait(lambda: last_row_ready(c.tty.screen, MANUAL_HELP) and 'h next page' in c.tty.screen.text(), 'budget case ready')
                c.tty.send(b'h')
                await c.wait(lambda: len(history(c.relay)) == 1, 'budget page admission')
                await c.relay.deliver('history', 'EVENT', primary[0])
                await c.relay.deliver('history', 'EOSE')
            end = 'deadline' if idle else 'budget'
            await c.wait(lambda: complete(c) and ('history ' + end) in c.tty.screen.text(),
                         'manual terminal ' + end + ' visible without extra input')
            c.tty.send(b'hhj')
            await c.wait(lambda: complete(c) and selected(c.tty.screen, primary[1]),
                         'terminal history rejects new h before input barrier')
            require('Primary history requested' not in c.tty.screen.text(),
                    'late h claimed a request after terminal history outcome')
            await c.relay.deliver('feed', 'EVENT', get('PAGE_AUTHOR_1_NOTE_120'))
            await c.wait(lambda: primary_frame(c, get('PAGE_AUTHOR_1_NOTE_120'), 1),
                         'live progress survives terminal manual history')
            require(len(history(c.relay)) == (0 if idle else 1), 'terminal history reopened')
            require(('history ' + end) in c.tty.screen.text(), 'terminal outcome lost after live progress')
            require('Primary history requested' not in c.tty.screen.text(), 'late h status survived new live frame')
            await c.finish()
        require(c.relay.contacts == 1 and not c.relay.active and not c.relay.tasks and
                not c.relay.retiring and not c.relay.errors and c.sentinel.contacts == 0,
                'terminal manual history cleanup')
        (out / 'result.json').write_text(json.dumps({'case': 'manual-' + end, 'passed': True}) + '\n')
    finally:
        ta.request_role = old


async def read_budget(image,out,count):
 require(count in (6,8),'frozen peer count')
 controls();out.mkdir()
 primary,second,get=fixture_rows()
 fresh=get('PAGE_AUTHOR_1_NOTE_120')
 b=ta.load_bundle();b['root']=primary[0];b['author']=primary[0]['pubkey']
 cache=out/'cache.jsonl';cache.write_text(''.join(json.dumps(e)+'\n' for e in primary+second))
 previous=ta.request_role;ta.request_role=lambda message,bundle:role(message,b['author'],second[0]['pubkey'],{primary[0]['id'],second[0]['id']},1700004000,1700004039,5)
 siblings=[]
 try:
  options=[]
  for index in range(count-1):
   peer=ta.ThreadRelay(b);siblings.append(peer);await peer.start();peer.gate.set();options+=['--relay',peer.url]
  options+=['--secondary-author',second[0]['pubkey'],'--history-manual','--history-since','1700004000','--history-until','1700004039','--history-page-size','5','--history-requests','3','--history-deadline-ms','15000']
  async with ta.ThreadCase([image]+options,out/'pty',cache,b) as c:
   peers=[*siblings,c.relay];first=peers[0]
   def all_have(roles):
    for peer in peers:require(not peer.errors,'peer validation: '+str(peer.errors))
    return all(all(peer.by_role(v) for v in roles) for peer in peers)
   await c.ready([primary[0]['content']]);await c.wait(lambda:all_have(('feed','profile')),'all primary feed/profile admissions')
   require(not any(peer.by_role('history') or peer.by_role('secondary') for peer in peers),'manual/secondary demand started without key')
   c.tty.send(b'a');await c.wait(lambda:last_row_ready(c.tty.screen, SECONDARY_HELP + ' · h history') and first.by_role('secondary') and second[0]['content'] in c.tty.screen.text(),'configured secondary demand and cached content')
   c.tty.send(b'\r');thread='thread:'+second[0]['id']
   await c.wait(lambda:all_have(('feed','profile',thread)),'all root requests while feed/profile pending')
   c.tty.send(b'h')
   try:
    await c.wait(lambda:last_row_ready(c.tty.screen, THREAD_HELP) and all_have(('feed','profile',thread)) and first.by_role('history'),'all explicit simultaneous reads')
   except BaseException as body:
    (out/'before-failure.json').write_text(json.dumps({'reason':str(body),'phase':'before stop or fixture cleanup','peers':[receipt(p) for p in peers]},indent=2)+'\n')
    try:await c.finish()
    except BaseException as cleanup:raise BaseExceptionGroup('overlap failure and graceful stop',[body,cleanup])
    raise
   for peer in peers:
    require(not peer.closes,'pending role retired before overlap witness')
   require(sum(len(p.requests) for p in peers)==count*3+2,'actual simultaneous read count differs')
   (out/'overlap.json').write_text(json.dumps({'requests':count*3+2,'peer_roles':[list(p.roles.values()) for p in peers]},indent=2)+'\n')
   await first.deliver('feed','EVENT',fresh)
   await c.wait(lambda:last_row_ready(c.tty.screen, THREAD_HELP) and ta.primary_progress(c.tty.screen.text(),1),'fresh primary progress at full read overlap')
   await c.finish()
   for peer in siblings:await retired(peer)
   require(all(not p.active and not p.errors for p in peers),'source active/error before fixture cleanup')
   (out/'before-cleanup.json').write_text(json.dumps([receipt(p) for p in peers],indent=2)+'\n')
 finally:
  ta.request_role=previous
  await close_peers([(p,out/f'peer-{i}.json') for i,p in enumerate(siblings)],sys.exception())
 require(all(not p.active and not p.tasks and not p.retiring and not p.errors for p in peers),'final peer retirement')
 require(c.sentinel.contacts==0 and not c.sentinel.active and not c.sentinel.errors,'hint contact/error')
 (out/'result.json').write_text(json.dumps({'case':'interactive-overlap-'+str(count),'passed':True})+'\n')

async def rapid_reopen(image, out):
    """One input batch closes and reopens while remote secondary data is stalled."""
    primary, secondary, get = fixture_rows()
    bundle = ta.load_bundle()
    bundle['root'], bundle['author'] = primary[0], primary[0]['pubkey']
    out.mkdir()
    cache = out / 'cache.jsonl'
    cache.write_text(''.join(json.dumps(event) + '\n' for event in primary + secondary))
    previous = ta.request_role
    ta.request_role = lambda message, _: role(message, bundle['author'], secondary[0]['pubkey'],
                                               {primary[0]['id'], secondary[0]['id']},
                                               1700004000, primary[0]['created_at'], 1)
    try:
        async with ta.ThreadCase([image, '--secondary-author', secondary[0]['pubkey']],
                                 out / 'pty', cache, bundle) as case:
            await case.ready([primary[0]['content']])
            await case.wait(lambda: last_row_ready(case.tty.screen, AUTHOR_HELP), 'complete primary before aba')
            case.tty.send(b'a')
            await case.wait(lambda: last_row_ready(case.tty.screen, SECONDARY_HELP) and
                            case.relay.by_role('secondary') and
                            selected(case.tty.screen, secondary[0]),
                            'first secondary wire identity before rapid reopen')
            old = case.relay.by_role('secondary')[1]
            case.tty.send(b'abaj')
            await case.wait(lambda: last_row_ready(case.tty.screen, SECONDARY_HELP) and
                            case.relay.by_role('secondary') and
                            case.relay.by_role('secondary')[1] != old and old in case.relay.closes and
                            selected(case.tty.screen, secondary[1]) and
                            secondary[1]['content'] in case.tty.screen.text(),
                            'new secondary after one aba input batch')
            secondary_identity(case.tty.screen, secondary, secondary[0]['pubkey'])
            require('secondary-closed' not in case.tty.screen.text(),
                    'prior close echo labeled stalled reopened secondary closed')
            current = case.relay.by_role('secondary')[1]
            fresh = get('PAGE_AUTHOR_2_NOTE_005')
            await case.relay.deliver('secondary', 'EVENT', fresh)
            await case.wait(lambda: last_row_ready(case.tty.screen, SECONDARY_HELP) and
                            fresh['content'] in case.tty.screen.text() and
                            selected(case.tty.screen, secondary[1]),
                            'new secondary progresses after stalled reopen')
            secondary_identity(case.tty.screen, secondary + [fresh], secondary[0]['pubkey'])
            await case.relay.deliver('feed', 'EVENT', get('PAGE_AUTHOR_1_NOTE_120'))
            await case.wait(lambda: last_row_ready(case.tty.screen, SECONDARY_HELP) and
                            ta.primary_progress(case.tty.screen.text(), 1),
                            'primary progress after rapid secondary reopen')
            require(selected(case.tty.screen, secondary[1]), 'primary progress moved rapid secondary selection')
            case.tty.send(b'b')
            await case.wait(lambda: last_row_ready(case.tty.screen, AUTHOR_HELP) and
                            current in case.relay.closes and
                            'verified feed' in case.tty.screen.text() and
                            selected(case.tty.screen, primary[0]),
                            'rapid reopen closes and retains primary selection')
            await case.finish()
        roles = list(case.relay.roles.values())
        require(roles.count('feed') == roles.count('profile') == 1 and
                roles.count('secondary') == 2 and
                len(roles) == 2 + roles.count('secondary'), 'rapid reopen demand bound')
        require(case.relay.contacts == 1 and not case.relay.active and not case.relay.tasks and
                not case.relay.retiring and not case.relay.errors, 'rapid reopen peer cleanup')
        require(case.sentinel.contacts == 0 and not case.sentinel.active and
                not case.sentinel.errors, 'rapid reopen hint scope')
        (out / 'result.json').write_text(json.dumps({'case': 'secondary-rapid-reopen', 'passed': True,
                                                  'secondary_wire_requests': roles.count('secondary')}) + '\n')
    finally:
        ta.request_role = previous
