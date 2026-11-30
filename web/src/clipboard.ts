import DOMPurify from 'dompurify';
import TurndownService from 'turndown';
import { gfm } from 'turndown-plugin-gfm';
const converter = new TurndownService({
  headingStyle: 'atx',
  bulletListMarker: '-',
  codeBlockStyle: 'fenced',
});
converter.use(gfm);
export function markdownHtml(html: string) {
  return converter.turndown(DOMPurify.sanitize(html));
}
export function clipboardMd(data: DataTransfer) {
  const html = data.getData('text/html');
  return html ? markdownHtml(html) : data.getData('text/plain');
}
