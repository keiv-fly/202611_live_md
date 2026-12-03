import {button, el} from './dom';

type Commit = {id:string; parents:string[]; subject:string; author:string; date:string; refs:string};
export type GitGraph = {commits:Commit[]; branches:string[]};

const svgNS = 'http://www.w3.org/2000/svg';
const x = (lane:number) => 8 + lane * 12;
const colors = ['var(--link)', 'var(--syntax-quote)', 'var(--syntax-keyword)', 'var(--syntax-string)'];

export function commitGraph(commits:Commit[], inspect:(id:string)=>void) {
  const section = el('details', 'commit-graph');
  section.open = true;
  section.append(el('summary', 'sectionlabel', 'Commit graph'));
  const list = el('ol');
  section.append(list);
  let lanes:string[] = [];
  for (const commit of commits) {
    // Each lane points to the next ancestor expected in topological order.
    let lane = lanes.indexOf(commit.id);
    const newTip = lane === -1;
    if (newTip) { lane = lanes.length; lanes.push(commit.id); }
    const next = lanes.filter(id => id !== commit.id);
    const missing = commit.parents.filter(id => !next.includes(id));
    next.splice(lane, 0, ...missing);
    const svg = document.createElementNS(svgNS, 'svg');
    svg.setAttribute('width', String(x(Math.max(lanes.length, next.length))));
    svg.setAttribute('height', '34');
    svg.setAttribute('aria-hidden', 'true');
    const line = (from:number, y1:number, to:number, y2:number) => {
      const path = document.createElementNS(svgNS, 'path');
      const mid = (y1+y2)/2;
      path.setAttribute('d', 'M '+x(from)+' '+y1+' C '+x(from)+' '+mid+' '+x(to)+' '+mid+' '+x(to)+' '+y2);
      path.setAttribute('stroke', colors[(y2 === 34 ? to : from) % colors.length]);
      path.setAttribute('stroke-width', '2');
      path.setAttribute('fill', 'none');
      svg.append(path);
    };
    lanes.forEach((id, i) => {
      if (id !== commit.id) line(i, 0, next.indexOf(id), 34);
      else if (!newTip) line(i, 0, i, 17);
    });
    for (const parent of commit.parents) line(lane, 17, next.indexOf(parent), 34);
    const dot = document.createElementNS(svgNS, 'circle');
    dot.setAttribute('cx', String(x(lane)));
    dot.setAttribute('cy', '17');
    dot.setAttribute('r', '4');
    dot.setAttribute('fill', colors[lane % colors.length]);
    svg.append(dot);

    const row = button('', () => inspect(commit.id), 'graph-row');
    const text = el('span', 'graph-text');
    const title = el('strong', '', commit.subject || '(empty commit message)');
    const details = [commit.refs, commit.id.slice(0,7), commit.author, commit.date].filter(Boolean).join(' · ');
    text.append(title, el('small', '', details));
    row.title = title.textContent+'\n'+details;
    row.append(svg, text);
    const item = el('li');
    item.append(row);
    list.append(item);
    lanes = next;
  }
  return section;
}
