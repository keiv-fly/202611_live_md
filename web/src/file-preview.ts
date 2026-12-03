import DOMPurify from 'dompurify';
import { apiUrl, el } from './dom';

const imageTypes = new Map(Object.entries({
  png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif',
  webp: 'image/webp', avif: 'image/avif', bmp: 'image/bmp', ico: 'image/x-icon',
}));

export async function previewFile(view: HTMLElement, path: string, signal: AbortSignal) {
  const name = path.split('/').pop()!;
  const extension = name.includes('.') ? name.split('.').pop()!.toLowerCase() : '';
  const url = apiUrl('download?path=' + encodeURIComponent(path));
  const tools = el('div', 'viewtools');
  const download = el('a', '', 'Download');
  download.href = url.href;
  download.download = name;
  tools.append(download);
  const content = el('div', 'file-preview');
  const message = (text: string) => content.replaceChildren(el('p', 'empty', text));
  message('Loading preview…');
  view.append(tools, content);

  try {
    url.searchParams.set('preview', 'true');
    const response = await fetch(url, { signal });
    if (response.status === 413) {
      message('This file exceeds the 4 MiB preview limit. Download it to open it.');
      return;
    }
    if (!response.ok) throw new Error('Could not open ' + name + ' (' + response.status + ').');
    const bytes = await response.arrayBuffer();
    if (signal.aborted) return;
    const imageType = imageTypes.get(extension);
    if (imageType) {
      const image = el('img');
      image.alt = name;
      image.onerror = () => message('Image preview unavailable. Download the file to open it.');
      image.src = URL.createObjectURL(new Blob([bytes], { type: imageType }));
      signal.addEventListener('abort', () => URL.revokeObjectURL(image.src), { once: true });
      content.replaceChildren(image);
      return;
    }

    let text: string;
    try {
      text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    } catch {
      message('Binary file. Download it to open it.');
      return;
    }
    if (/[\x00-\x08\x0e-\x1f]/.test(text)) {
      message('Binary file. Download it to open it.');
    } else if (extension === 'html' || extension === 'htm') {
      const frame = el('iframe');
      frame.title = name;
      frame.setAttribute('sandbox', '');
      frame.referrerPolicy = 'no-referrer';
      const policy = "default-src 'none'; img-src data:; style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'";
      frame.srcdoc = '<!doctype html><meta http-equiv="Content-Security-Policy" content="' + policy + '">' +
        DOMPurify.sanitize(text, { USE_PROFILES: { html: true }, ADD_TAGS: ['style'],
          FORCE_BODY: true, FORBID_TAGS: ['form', 'input', 'button'], FORBID_ATTR: ['href', 'srcset'] });
      content.replaceChildren(frame);
    } else {
      content.replaceChildren(el('pre', '', text));
    }
  } catch (error) {
    if (!signal.aborted) message(error instanceof Error ? error.message : 'File preview unavailable.');
  }
}
