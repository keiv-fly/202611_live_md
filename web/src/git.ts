import {api, button, dialog, el, icon, iconButton, markdownIcon, report} from './dom';
import './git.css';

type Status = {branch:string; changes:string[]; staged:string[]; conflicts:string[]; paired?:string[]; remotes:string[]; remote:string; ahead:number|null; behind:number|null; stale:boolean};
type Result = {text:string; log?:string};
const git=<T>(action:string, options:Record<string,unknown>={})=>api<T>('git',{action,...options});
const statusRequests = new WeakMap<HTMLElement, symbol>();
export async function gitPanel(container:HTMLElement, branch:(name:string)=>void, openFile:(path:string)=>void,isAdmin:boolean, refreshFiles:()=>Promise<void>){
  const scope=new URLSearchParams(location.search).get('workspace') || 'default';
  const remoteKey='git-remote:'+scope+':'+(new URLSearchParams(location.search).get('branch') || '');
  const request = Symbol();
  statusRequests.set(container, request);
  const status=await git<Status>('status',{remote:sessionStorage.getItem(remoteKey)});
  if (!container.isConnected || statusRequests.get(container) !== request) return;
  branch(status.branch);
  const panel=el('section','git-panel');
  container.replaceChildren(panel);
  const refresh=()=>gitPanel(container,branch,openFile,isAdmin,refreshFiles);
  const change=async(action:string,options:Record<string,unknown>={})=>{
    const showLog=(text:string)=>{
      const d=dialog('Git '+action+' error log');
      d.classList.add('git-dialog');
      d.append(el('pre','diff',text));
    };
    let result:Result;
    try { result=await git<Result>(action,options); }
    catch(error) { showLog(error instanceof Error ? error.message : String(error)); return; }
    if(result.log)showLog(result.text+'\n\n'+result.log);
    if (action === 'pull' || action === 'push') await Promise.all([refresh(), refreshFiles()]);
    else await refresh();
    if(result.text&&!result.log)report(result.text);
  };
  const showDiff=async(path:string,staged:boolean,revision?:string)=>{
    const {text}=await git<Result>('diff',{path,staged,revision});
    const d=dialog(path||'Commit changes');
    d.classList.add('git-dialog');
    const lines=el('pre','diff');
    for(const line of text.split('\n')){
      const style=line.startsWith('+++ ') || line.startsWith('--- ') ? 'diff-header' :
        line.startsWith('+')?'added':line.startsWith('-')?'removed':line.startsWith('@@')?'hunk':'';
      lines.append(el('span',style,line+'\n'));
    }
    d.append(lines);
  };
  const history=async()=>{
    const {text}=await git<Result>('history');
    const d=dialog('Commit history');
    d.classList.add('git-dialog');
    for(const line of text.split('\n')){
      const match=/^([0-9a-f]{40}) (.*)$/.exec(line);
      if(match)d.append(button(match[1].slice(0,7)+' · '+match[2],()=>showDiff('',false,match[1]),'git-history'));
      else if(line.trim())d.append(el('div','git-history-path',line));
    }
  };
  const row=el('div','git-actions');
  const remoteLabel=el('label','','Remote');
  const remote=el('select');
  for(const name of status.remotes)remote.append(new Option(name,name));
  if(!status.remotes.length)remote.append(new Option('No remotes configured',''));
  remote.value=status.remote;
  remote.disabled=!status.remotes.length;
  remoteLabel.append(remote);
  remote.onchange=async()=>{
    sessionStorage.setItem(remoteKey,remote.value);
    panel.inert=true;
    try { await refresh(); }
    catch(error) { remote.value=status.remote; sessionStorage.setItem(remoteKey,status.remote); report(error); }
    finally { panel.inert=false; }
  };
  const pull=button('Pull',()=>change('pull',{remote:status.remote}));
  const push=button('Push',()=>change('push',{remote:status.remote}));
  pull.disabled=push.disabled=!status.remote;
  row.append(pull,push,button('History',history));
  const switcher=button('Switch branch',async()=>{
    const options=await api<{branches:string[]}>('branches');
    const d=dialog('Switch branch');
    for(const name of options.branches){
      d.append(button(name,()=>{const next=new URL(location.href);next.searchParams.set('branch',name);location.assign(next.href);},'git-history'));
    }
  });
  const message=el('textarea');
  message.placeholder='Commit message';message.setAttribute('aria-label','Commit message');
  message.value=sessionStorage.getItem('git-message:'+scope+':'+status.branch)||'';
  message.oninput=()=>sessionStorage.setItem('git-message:'+scope+':'+status.branch,message.value);
  const submit=button('Commit staged changes',async()=>{
    await git<Result>('commit',{message:message.value});
    sessionStorage.removeItem('git-message:'+scope+':'+status.branch);await refresh();
  },'primary');
  const heading = el('h3', 'git-branch', status.branch);
  heading.prepend(icon('git-branch'));
  panel.append(heading,switcher,remoteLabel);
  if(isAdmin) {
    const configure=el('a','quiet','Configure remotes');
    const url = new URL('/settings', location.origin);
    url.search = location.search;
    url.searchParams.set('section', 'workspace');
    configure.href = url.href;
    panel.append(configure);
  } else if(!status.remotes.length)panel.append(el('small','quiet','Ask the workspace admin to add a remote in Settings.'));
  if(status.ahead!==null)panel.append(el('small','quiet',status.ahead+' ahead · '+status.behind+' behind'));
  panel.append(row,message,submit);
  if(status.stale)panel.append(el('p','quiet','The branch advanced. Unstage and review your snapshot.'));
  const conflict=async(path:string)=>{
    const versions=await git<Record<string,string|null>>('conflict',{path});
    const d=dialog('Resolve '+path);d.classList.add('git-dialog');
    for(const key of ['base','current','incoming']){
      const group=el('details'), heading=el('summary','',key);
      group.append(heading,el('pre','diff',versions[key]??'(absent)')); d.append(group);
    }
    if(path.endsWith('.md'))d.append(button('Edit merged document',()=>{d.close();openFile(path);}));
    else {
      const {text}=await api<Result>('file?path='+encodeURIComponent(path));
      const field=el('textarea'); field.value=text;d.append(field,button('Save resolved sidecar',async()=>{
        JSON.parse(field.value);await api('file',{path,previous:text,text:field.value},'PUT');d.close();await refresh();
      }));
    }
  };
  for(const [label,files,staged] of [['Conflicts',status.conflicts,false],['Staged changes',status.staged,true],['Changes',status.changes,false]] as const){
    if(!files.length)continue;
    panel.append(el('h4','sectionlabel',label+' · '+files.length));
    for(const path of files){
      const r=el('div','git-file');
      const file = button(path,()=>label==='Conflicts'?conflict(path):showDiff(path,staged),'git-path');
      file.prepend(path.endsWith('.md') ? markdownIcon() : icon('file-code'));
      file.title = path;
      r.append(file);
      const toggle=iconButton(staged?'remove':'add',(staged?'Unstage ':'Stage ')+path,()=>change(staged?'unstage':'stage',{path}));
      if(!staged && path.endsWith('.md') && status.paired?.includes(path)){
        const pair=iconButton('diff-multiple','Stage document and discussion',()=>change('stage_pair',{path}));
        r.append(pair);
      }
      r.append(toggle);panel.append(r);
    }
  }
  if(!status.changes.length&&!status.staged.length&&!status.conflicts.length)panel.append(el('p','quiet','Working tree clean.'));
}
