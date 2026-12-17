/**
 * Safe client-side renderer for note history, commit history, and maintainer activity.
 *
 * Parses server-sanitized HTML from `data-history-html` / `data-history-diff` attributes
 * inside an inert DOMParser document, strips any unsafe elements/attributes as defense-in-depth,
 * converts local Anki <img> tags to click-to-load placeholders (or missing-image badges on
 * hard-deleted notes), and transfers DOM nodes directly via `replaceChildren` (never `innerHTML`).
 */
window.HistoryRenderer = (function () {
    'use strict';

    const UNSAFE_ELEMENTS_SELECTOR =
        'script, iframe, object, embed, form, base, meta, link, style, template, noscript, foreignobject, use, animate, set';
    const URL_ATTRIBUTES = new Set([
        'href',
        'src',
        'xlink:href',
        'action',
        'formaction',
        'srcset',
        'poster',
        'background'
    ]);
    const SAFE_DATA_IMAGE_RE = /^data:image\/(png|jpe?g|gif|webp);/i;
    const PLACEHOLDER_IMG_SRC = '/static/images/click_to_show.webp';
    const ERROR_IMG_SRC = '/static/images/placeholder-error.png';

    let clickListenerAttached = false;

    function isUnsafeUrl(value, attrName) {
        if (typeof value !== 'string') return false;
        // Strip ASCII control characters and whitespace before checking protocol scheme.
        const normalized = value.replace(/[\u0000-\u0020]+/g, '').toLowerCase();
        if (
            normalized.startsWith('javascript:') ||
            normalized.startsWith('vbscript:')
        ) {
            return true;
        }
        if (normalized.startsWith('data:')) {
            return attrName !== 'src' || !SAFE_DATA_IMAGE_RE.test(normalized);
        }
        return false;
    }

    function isLocalAnkiImageSrc(src) {
        if (!src || typeof src !== 'string') return false;
        const trimmed = src.trim();
        if (!trimmed) return false;
        if (
            trimmed.startsWith('http://') ||
            trimmed.startsWith('https://') ||
            trimmed.startsWith('/') ||
            trimmed.startsWith('data:image/') ||
            trimmed.startsWith('blob:')
        ) {
            return false;
        }
        return trimmed.includes('.');
    }

    function unescapeAttr(raw) {
        if (raw === undefined || raw === null || raw === '') return '';
        if (window.HtmlDiffUtils && typeof window.HtmlDiffUtils.unescapeHtml === 'function') {
            return window.HtmlDiffUtils.unescapeHtml(raw);
        }
        return String(raw);
    }

    function parseSafeFragment(html) {
        const parser = new DOMParser();
        const doc = parser.parseFromString(html, 'text/html');
        const container = doc.body || doc.createElement('div');

        const unsafeNodes = container.querySelectorAll(UNSAFE_ELEMENTS_SELECTOR);
        for (let i = unsafeNodes.length - 1; i >= 0; i--) {
            const node = unsafeNodes[i];
            if (node.parentNode) {
                node.parentNode.removeChild(node);
            }
        }

        const allElements = container.querySelectorAll('*');
        for (let i = 0; i < allElements.length; i++) {
            const el = allElements[i];
            const attrs = Array.from(el.attributes);
            for (let j = 0; j < attrs.length; j++) {
                const attr = attrs[j];
                const name = attr.name.toLowerCase();
                if (name.startsWith('on') || name === 'srcdoc') {
                    el.removeAttribute(attr.name);
                } else if (URL_ATTRIBUTES.has(name) && isUnsafeUrl(attr.value, name)) {
                    el.removeAttribute(attr.name);
                }
            }
        }

        return { doc, container };
    }

    function prepareInertImages(doc, container, noteContext) {
        const imgs = Array.from(container.querySelectorAll('img'));
        const canLoad = Boolean(noteContext && noteContext.noteExists && noteContext.noteId);

        for (let i = 0; i < imgs.length; i++) {
            const img = imgs[i];
            const rawSrc = img.getAttribute('src') || '';
            if (!isLocalAnkiImageSrc(rawSrc)) {
                continue;
            }
            const filename = rawSrc.trim();
            if (canLoad) {
                img.classList.add('lazy-load-image');
                img.setAttribute('src', PLACEHOLDER_IMG_SRC);
                img.setAttribute('data-filename', filename);
                if (!img.getAttribute('alt')) {
                    img.setAttribute('alt', filename);
                }
                img.setAttribute('title', 'Click to load image: ' + filename);
            } else {
                const badge = doc.createElement('span');
                badge.className = 'history-missing-image';
                const icon = doc.createElement('i');
                icon.className = 'fa-regular fa-image';
                icon.setAttribute('aria-hidden', 'true');
                badge.appendChild(icon);
                badge.appendChild(doc.createTextNode(' ' + filename));
                if (img.parentNode) {
                    img.parentNode.replaceChild(badge, img);
                }
            }
        }
    }

    function getNoteContext(element) {
        if (!element || typeof element.closest !== 'function') {
            return { noteId: null, noteExists: false };
        }
        const host = element.closest('[data-note-id]');
        if (!host) {
            return { noteId: null, noteExists: false };
        }
        const rawId = (host.getAttribute('data-note-id') || '').trim();
        const noteId = rawId && rawId !== '0' ? rawId : null;
        const existsAttr = host.getAttribute('data-note-exists');
        const noteExists = existsAttr === null ? Boolean(noteId) : existsAttr === 'true';
        return { noteId, noteExists };
    }

    function safeRenderInto(target, html, noteContext) {
        if (!target) return;
        const text = typeof html === 'string' ? html : '';
        if (text.trim() === '') {
            const ownerDoc = target.ownerDocument || document;
            const placeholder = ownerDoc.createElement('span');
            placeholder.className = 'history-empty-placeholder';
            placeholder.textContent = '(empty)';
            target.replaceChildren(placeholder);
            target.dataset.historyRendered = 'true';
            return;
        }

        const { doc, container } = parseSafeFragment(text);
        prepareInertImages(doc, container, noteContext);
        // Transfer nodes directly into the live DOM without re-serializing via innerHTML.
        target.replaceChildren(...Array.from(container.childNodes));
        target.dataset.historyRendered = 'true';
    }

    function hydrateContainer(root) {
        const scope = root || document;

        const diffHosts = scope.querySelectorAll('[data-history-diff]:not([data-history-rendered="true"])');
        for (let i = 0; i < diffHosts.length; i++) {
            const host = diffHosts[i];
            const rawDiff = host.getAttribute('data-history-diff');
            const diffHtml = unescapeAttr(rawDiff);
            if (!diffHtml || diffHtml.trim() === '') {
                continue;
            }
            if (!window.HtmlDiffUtils || typeof window.HtmlDiffUtils.splitDiff !== 'function') {
                continue;
            }
            const beforeEl = host.querySelector('[data-diff-side="before"]');
            const afterEl = host.querySelector('[data-diff-side="after"]');
            if (!beforeEl && !afterEl) {
                continue;
            }

            const processed =
                window.ImageHandler && typeof window.ImageHandler.processHtmlDiffs === 'function'
                    ? window.ImageHandler.processHtmlDiffs('', '', diffHtml)
                    : diffHtml;
            const split = window.HtmlDiffUtils.splitDiff(processed);
            const ctx = getNoteContext(host);

            if (beforeEl) {
                safeRenderInto(beforeEl, split.deletions, ctx);
            }
            if (afterEl) {
                safeRenderInto(afterEl, split.insertions, ctx);
            }
            host.dataset.historyRendered = 'true';
        }

        const htmlNodes = scope.querySelectorAll('[data-history-html]:not([data-history-rendered="true"])');
        for (let i = 0; i < htmlNodes.length; i++) {
            const el = htmlNodes[i];
            const rawHtml = el.getAttribute('data-history-html');
            const html = unescapeAttr(rawHtml);
            safeRenderInto(el, html, getNoteContext(el));
        }
    }

    async function handleLazyImageClick(event) {
        const target = event.target;
        if (!target || typeof target.closest !== 'function') return;
        const img = target.closest('img.lazy-load-image');
        if (!img) return;
        if (img.dataset.loading === 'true' || img.dataset.loaded === 'true') return;

        const filename = img.getAttribute('data-filename');
        const ctx = getNoteContext(img);
        if (
            !filename ||
            !ctx.noteId ||
            !ctx.noteExists ||
            !window.ApiService ||
            typeof window.ApiService.getPresignedImageUrl !== 'function'
        ) {
            return;
        }

        img.dataset.loading = 'true';
        img.classList.add('loading-image');

        try {
            const response = await window.ApiService.getPresignedImageUrl(
                filename,
                'note',
                String(ctx.noteId)
            );
            if (response && response.success && response.presigned_url) {
                img.src = response.presigned_url;
                img.alt = filename;
                img.dataset.loaded = 'true';
                img.classList.remove('lazy-load-image', 'loading-image');
                img.classList.add('loaded-image');
            } else {
                throw new Error('Invalid presigned URL response');
            }
        } catch (err) {
            console.error('Error loading history image:', filename, err);
            img.src = ERROR_IMG_SRC;
            img.alt = 'Error loading: ' + filename;
            img.classList.remove('loading-image');
            img.classList.add('error-image');
        } finally {
            delete img.dataset.loading;
        }
    }

    function attachClickListener() {
        if (clickListenerAttached || typeof document === 'undefined') return;
        document.addEventListener('click', handleLazyImageClick);
        clickListenerAttached = true;
    }

    function renderAll() {
        attachClickListener();
        hydrateContainer(document);

        if (window.MathJaxEngine) {
            if (typeof window.MathJaxEngine.updateToggleVisibility === 'function') {
                window.MathJaxEngine.updateToggleVisibility();
            }
            if (
                typeof window.MathJaxEngine.isEnabled === 'function' &&
                window.MathJaxEngine.isEnabled() &&
                typeof window.MathJaxEngine.renderInElement === 'function'
            ) {
                window.MathJaxEngine.renderInElement(document);
            }
        }
    }

    if (typeof document !== 'undefined') {
        if (document.readyState === 'loading') {
            document.addEventListener('DOMContentLoaded', renderAll);
        } else {
            attachClickListener();
            if (
                document.querySelector(
                    '[data-history-html]:not([data-history-rendered="true"]), [data-history-diff]:not([data-history-rendered="true"])'
                )
            ) {
                renderAll();
            }
        }
    }

    return {
        renderAll: renderAll,
        hydrateContainer: hydrateContainer,
        safeRenderInto: safeRenderInto
    };
})();
