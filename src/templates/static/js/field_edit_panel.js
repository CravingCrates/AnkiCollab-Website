/**
 * FieldEditPanel - Handles the "Edit All Fields" panel for editing suggestions.
 * Provides an inline expansion to edit all fields of a note at once.
 */
window.FieldEditPanel = (function() {
    'use strict';

    // --- State ---
    let activePanel = null;
    let originalFieldData = new Map(); // Store original data for cancel/restore
    const previewTimers = new Map();
    const fieldHasMathMap = new Map();

    // --- Constants ---
    const PARAGRAPH_CLEANUP_EVENTS = 'tbwpaste.paragraphCleanup tbwblur.paragraphCleanup';

    // --- Configuration ---
    const TRUMBOWYG_OPTIONS = {
        svgPath: '/static/plugins/trumbowyg/ui/icons.svg',
        semantic: false,
        tagsToRemove: ['script'],
        removeformatPasted: true,
        resetCss: true,
        changeActiveDropdownIcon: true,
        autogrow: true,
        // Preserve textless addon/media elements matching cleanser.rs allowed tags/attributes
        // (excludes [style] so empty styled spans left after deleting text do not block clearing)
        tagsToKeep: [
            'hr',
            'img',
            'embed',
            'iframe',
            'input',
            'svg',
            'audio',
            'video',
            'canvas',
            'table',
            '[class]',
            '[id]',
            '[data-src]',
            '[data-sc-content]',
            '[data-sc-class]',
            '[data-sc-code]',
            '[data-sc-source]',
            '[onclick]',
            '[title]',
            '[lang]',
        ],
        btnsDef: {
            customImage: {
                fn() {
                    alert('Direct image upload is not supported. Please add images via Anki and suggest the change.');
                },
                title: 'Insert Image (Disabled)',
                text: 'Image',
                ico: 'insertImage',
            },
            underline: {
                key: 'U',
                tag: 'u',
            },
        },
        btns: [
            ['viewHTML'],
            ['undo', 'redo'],
            ['strong', 'em', 'underline'],
            ['superscript', 'subscript'],
            ['link'],
            ['customImage'],
            ['foreColor'],
            ['justifyLeft', 'justifyCenter', 'justifyRight', 'justifyFull'],
            ['unorderedList', 'orderedList'],
            ['horizontalRule'],
            ['removeformat'],
            ['mathjaxInline', 'mathjaxDisplay'],
            ['fullscreen'],
        ],
    };

    /**
     * Computes wrapped/converted MathJax text and target caret offset for a selection.
     * @param {string} selectedText
     * @param {boolean} display - true for centered \[...\], false for inline \(...\)
     * @returns {{ text: string, caretOffset: number }}
     */
    function formatMathJaxInsertion(selectedText, display) {
        const open = display ? '\\[' : '\\(';
        const close = display ? '\\]' : '\\)';
        const otherOpen = display ? '\\(' : '\\[';
        const otherClose = display ? '\\)' : '\\]';

        if (typeof selectedText !== 'string' || !selectedText.trim()) {
            return { text: open + close, caretOffset: open.length };
        }

        const match = /^(\s*)([\s\S]*?)(\s*)$/.exec(selectedText);
        const leading = match ? match[1] : '';
        const trimmed = match ? match[2] : selectedText.trim();
        const trailing = match ? match[3] : '';

        if (trimmed.length >= open.length + close.length && trimmed.startsWith(open) && trimmed.endsWith(close)) {
            return { text: selectedText, caretOffset: selectedText.length };
        }

        if (trimmed.length >= otherOpen.length + otherClose.length && trimmed.startsWith(otherOpen) && trimmed.endsWith(otherClose)) {
            const inner = trimmed.slice(otherOpen.length, trimmed.length - otherClose.length);
            const text = leading + open + inner + close + trailing;
            return { text, caretOffset: leading.length + open.length + inner.length + close.length };
        }

        const text = leading + open + trimmed + close + trailing;
        return { text, caretOffset: leading.length + open.length + trimmed.length + close.length };
    }

    /**
     * Inserts or wraps an inline (\(...\)) or centered (\[...\]) MathJax expression
     * at the current selection inside the given field editor.
     * @param {jQuery} $editor
     * @param {boolean} display
     * @returns {boolean}
     */
    function insertMathJaxField($editor, display) {
        const instance = $editor.data('trumbowyg');
        const editorEl = (instance && instance.$ed && instance.$ed[0]) || $editor[0];
        if (!editorEl) return false;

        const doc = editorEl.ownerDocument || document;
        const win = doc.defaultView || window;
        const sel = typeof win.getSelection === 'function' ? win.getSelection() : null;

        let range = null;
        if (sel && sel.rangeCount > 0) {
            const candidate = sel.getRangeAt(0);
            const ancestor = candidate && candidate.commonAncestorContainer;
            if (ancestor && (ancestor === editorEl || (typeof editorEl.contains === 'function' && editorEl.contains(ancestor)))) {
                range = candidate;
            }
        }

        const selectedText = range ? String(range.toString()) : '';
        const { text, caretOffset } = formatMathJaxInsertion(selectedText, Boolean(display));

        const setCollapsedCaret = (node, offset) => {
            if (!sel || typeof doc.createRange !== 'function') return;
            try {
                const caretRange = doc.createRange();
                caretRange.setStart(node, offset);
                caretRange.collapse(true);
                sel.removeAllRanges();
                sel.addRange(caretRange);
            } catch (_) {
                // Ignore selection placement errors in non-interactive environments
            }
        };

        if (range) {
            let insertedViaExec = false;
            if (typeof doc.execCommand === 'function') {
                try {
                    insertedViaExec = Boolean(doc.execCommand('insertText', false, text));
                } catch (_) {
                    insertedViaExec = false;
                }
            }

            if (insertedViaExec) {
                if (caretOffset < text.length && sel && sel.anchorNode && sel.anchorNode.nodeType === Node.TEXT_NODE) {
                    const back = text.length - caretOffset;
                    if (sel.anchorOffset >= back) {
                        setCollapsedCaret(sel.anchorNode, sel.anchorOffset - back);
                    }
                }
            } else {
                range.deleteContents();
                const textNode = doc.createTextNode(text);
                range.insertNode(textNode);
                setCollapsedCaret(textNode, caretOffset);
            }
        } else {
            const textNode = doc.createTextNode(text);
            editorEl.appendChild(textNode);
            setCollapsedCaret(textNode, caretOffset);
        }

        if (instance && typeof instance.syncCode === 'function') {
            instance.syncCode();
        }
        if (instance && typeof instance.syncTextarea === 'function') {
            instance.syncTextarea();
        }

        $editor.trigger('tbwchange');
        const pos = $editor.data('position');
        if (pos !== undefined) {
            updateMathJaxPreview(pos);
        }
        return true;
    }

    /**
     * Builds per-editor Trumbowyg options with MathJax toolbar buttons bound to $editor.
     * @param {jQuery} $editor
     * @returns {Object}
     */
    function buildTrumbowygOptions($editor) {
        return {
            ...TRUMBOWYG_OPTIONS,
            btnsDef: {
                ...TRUMBOWYG_OPTIONS.btnsDef,
                mathjaxInline: {
                    fn() {
                        insertMathJaxField($editor, false);
                    },
                    title: 'Insert inline MathJax (\\(...\\))',
                    text: '\\(x\\)',
                    hasIcon: false,
                    class: 'trumbowyg-mathjax-btn',
                },
                mathjaxDisplay: {
                    fn() {
                        insertMathJaxField($editor, true);
                    },
                    title: 'Insert centered MathJax (\\[...\\])',
                    text: '\\[x\\]',
                    hasIcon: false,
                    class: 'trumbowyg-mathjax-btn',
                },
            },
            btns: TRUMBOWYG_OPTIONS.btns.map((group) => group.slice()),
        };
    }

    // --- Public API ---

    /**
     * Opens the edit drawer for a note within a specific commit context.
     * @param {string|number} noteId - The note ID
     * @param {string|number} commitId - The commit ID to scope changes to
     * @param {HTMLElement} triggerElement - The button that triggered this action
     */
    async function open(noteId, commitId, triggerElement) {
        const $noteCard = $(`#${noteId}`);
        if (!$noteCard.length) {
            console.error('Could not find note card for ID:', noteId);
            return;
        }

        // Close any existing panel first
        if (activePanel) {
            close(activePanel.noteId);
        }

        // Show loading state
        const $trigger = $(triggerElement);
        $trigger.prop('disabled', true).addClass('loading');
        const originalHtml = $trigger.html();
        $trigger.html('<i class="fa-solid fa-spinner fa-spin"></i>');

        // Helper to restore button state
        const restoreButton = () => {
            $trigger.prop('disabled', false).removeClass('loading').html(originalHtml);
        };

        try {
            // Fetch all fields data from API
            const response = await ApiService.getAllFieldsForEdit(noteId, commitId);
            
            if (response.error) {
                console.error('Error fetching fields:', response.error);
                restoreButton();
                return;
            }

            // Store state
            activePanel = {
                noteId: noteId,
                commitId: commitId,
                $noteCard: $noteCard,
                fieldsData: response.fields,
                noteReviewed: response.note_reviewed,
                triggerElement: triggerElement || document.activeElement
            };

            // Store original data for each field
            originalFieldData.clear();
            response.fields.forEach(field => {
                originalFieldData.set(field.position, {
                    reviewedContent: field.reviewed_content,
                    suggestionContent: field.suggestion_content,
                    suggestionId: field.suggestion_id,
                    inherited: field.inherited,
                    name: field.name || 'Field ' + field.position
                });
            });

            // Render the drawer (appended to body, not inside note card)
            renderPanel($noteCard, response, commitId);

            // Get references to the drawer elements
            const $overlay = $('.edit-drawer-overlay');
            const $panel = $('.edit-all-fields-panel');

            // Force reflow then open with animation
            $panel[0].offsetHeight;
            requestAnimationFrame(() => {
                $overlay.addClass('open');
                $panel.addClass('open');
            });

            // Wait for transition to complete before initializing editors
            await new Promise(resolve => setTimeout(resolve, 320));
            
            // Initialize editors AFTER drawer is visible
            await initializeEditors($panel, noteId);
            
            // Restore button after successful initialization
            restoreButton();

            // Move keyboard focus into the dialog after trigger button is restored/hidden from background flow
            const closeBtn = $panel.find('.edit-panel-close')[0];
            if (closeBtn) {
                closeBtn.focus();
            } else {
                $panel[0].focus();
            }

        } catch (error) {
            console.error('Failed to open edit panel:', error);
            restoreButton();
        }
    }

    /**
     * Closes the edit drawer and restores state.
     * @param {string|number} noteId - The note ID
     */
    function close(noteId) {
        const previousTrigger = activePanel && activePanel.triggerElement;
        $(document).off('keydown.fieldEditPanelDrawer');
        previewTimers.forEach(timerId => clearTimeout(timerId));
        previewTimers.clear();
        fieldHasMathMap.clear();

        // Destroy all editors and event handlers
        $('.edit-all-fields-panel .edit-field-editor').each(function() {
            try {
                $(this).off('.fieldEditPanel');
                $(this).off('.mathjaxPreview');
                $(this).off(PARAGRAPH_CLEANUP_EVENTS);
                $(this).trumbowyg('destroy');
            } catch (e) {
                // Editor might already be destroyed
            }
        });

        // Animate out
        const $overlay = $('.edit-drawer-overlay');
        const $panel = $('.edit-all-fields-panel');
        $overlay.removeClass('open');
        $panel.removeClass('open');

        // Remove after transition
        setTimeout(() => {
            $overlay.remove();
            $panel.remove();
            if (previousTrigger && previousTrigger.isConnected && typeof previousTrigger.focus === 'function') {
                previousTrigger.focus();
            }
        }, 300);

        // Clear state
        if (activePanel && String(activePanel.noteId) === String(noteId)) {
            activePanel = null;
        }
        originalFieldData.clear();
    }

    /**
     * Saves all modified fields in the panel.
     * @param {string|number} noteId - The note ID
     * @returns {Promise<boolean>} - True if save was successful
     */
    async function save(noteId) {
        if (!activePanel || String(activePanel.noteId) !== String(noteId)) {
            console.error('No active panel for note:', noteId);
            return false;
        }

        const $noteCard = activePanel.$noteCard;
        const $panel = $('.edit-all-fields-panel');
        const $saveBtn = $panel.find('.save-all-fields-btn');
        const $cancelBtn = $panel.find('.cancel-all-fields-btn');
        const $status = $panel.find('.edit-panel-status');

        // Collect modified fields
        const modifiedFields = collectModifiedFields($panel);
        
        if (modifiedFields.length === 0) {
            $status.html('<span class="text-muted">No changes to save.</span>');
            setTimeout(() => $status.text(''), 3000);
            return true;
        }

        // Show saving state - disable both buttons to prevent duplicate calls
        $saveBtn.prop('disabled', true).addClass('loading');
        $cancelBtn.prop('disabled', true);
        const originalBtnHtml = $saveBtn.html();
        $saveBtn.html('<i class="fa-solid fa-spinner fa-spin"></i> Saving...');
        $status.html('<span class="text-info">Saving changes...</span>');

        try {
            const response = await ApiService.batchUpdateFieldSuggestions(
                activePanel.noteId,
                activePanel.commitId,
                modifiedFields
            );

            if (!response.success) {
                throw new Error('Save failed');
            }

            // Show success
            const changeCount = response.updated_count + response.created_count;
            $status.html('<span class="text-success"><i class="fa-solid fa-check"></i> Saved ' + changeCount + ' field(s)!</span>');

            // Update the note card's diff views in-place using the returned diff HTML
            if (response.fields && response.fields.length > 0) {
                response.fields.forEach(function(fieldResult) {
                    // Handle "removed" suggestions: the suggestion was deleted because
                    // the edited content matches the reviewed content.
                    if (fieldResult.action === 'removed') {
                        // Remove the row-locked field row (commit page) or legacy suggestion box
                        var $removedDiff = $noteCard.find('.diff-content[data-field-id="' + fieldResult.field_id + '"]:not(.original-content)');
                        if ($removedDiff.length) {
                            var $diffRow = $removedDiff.closest('.field-diff-row');
                            if ($diffRow.length) {
                                $diffRow.remove();
                            } else {
                                var $suggestionBox = $removedDiff.closest('.suggestion-box');
                                // Also remove the corresponding original-content field-item
                                var $origContent = $noteCard.find('.original-content[data-field-id="' + fieldResult.field_id + '"]:not(.diff-content)');
                                if ($origContent.length) {
                                    $origContent.closest('.field-item').remove();
                                }
                                $suggestionBox.remove();
                            }
                        }
                        return;
                    }
                    
                    if (!fieldResult.diff_html) return;
                    
                    // Find the diff div by field_id (works for "updated" fields)
                    var $diffDiv = $noteCard.find('.diff-content[data-field-id="' + fieldResult.field_id + '"]');
                    
                    // For "created" fields, the original DOM had a different (or no) field_id.
                    // In that case, we need to add a new field item (or row-locked field row).
                    if (!$diffDiv.length && fieldResult.position !== undefined) {
                        var fieldName = '';
                        // Get field name from originalFieldData (populated when panel opened)
                        var origData = originalFieldData.get(fieldResult.position);
                        if (origData && origData.name) {
                            fieldName = origData.name;
                        }
                        if (!fieldName) {
                            var $rowItem = $noteCard.find('.comparison-fields-list .field-diff-row[data-position="' + fieldResult.position + '"] .field-name').first();
                            if ($rowItem.length) {
                                fieldName = $rowItem.text().trim();
                            } else {
                                // Fallback: try to get field name from the legacy original side
                                var $origItems = $noteCard.find('.original-side .field-item');
                                if ($origItems.length > fieldResult.position) {
                                    fieldName = $origItems.eq(fieldResult.position).find('.field-name').text().trim();
                                }
                            }
                        }
                        if (!fieldName) fieldName = 'Field ' + fieldResult.position;
                        
                        // Get the edited content for the new-content data attribute
                        var editedContent = '';
                        var $editor = $panel.find('.edit-field-editor[data-position="' + fieldResult.position + '"]');
                        if ($editor.length) {
                            try { editedContent = $editor.trumbowyg('html') || ''; } catch(e) { editedContent = ''; }
                        }
                        
                        // Get original reviewed content
                        var reviewedContent = origData ? (origData.reviewedContent || '') : '';
                        var safeFieldName = $('<span>').text(fieldName).html();
                        var $fieldsList = $noteCard.find('.comparison-fields-list');

                        if ($fieldsList.length) {
                            var newRowHtml = '<div class="field-diff-row" data-field-id="' + fieldResult.field_id + '" data-position="' + fieldResult.position + '">' +
                                '<div class="diff-cell original-cell field-item">' +
                                    '<div class="field-header"><div class="field-name">' + safeFieldName + '</div></div>' +
                                    '<div class="field-content note-content-display original-content"' +
                                    ' data-field-id="' + fieldResult.field_id + '"' +
                                    ' data-position="' + fieldResult.position + '"' +
                                    ' data-content="' + escapeAttr(reviewedContent) + '"></div>' +
                                '</div>' +
                                '<div class="diff-cell suggestion-cell field-item suggestion-box" data-field-id="' + fieldResult.field_id + '" data-position="' + fieldResult.position + '">' +
                                    '<div class="field-header"><div class="field-name">' + safeFieldName + '</div></div>' +
                                    '<div class="field-content note-content-display diff-content"' +
                                    ' data-field-id="' + fieldResult.field_id + '"' +
                                    ' data-position="' + fieldResult.position + '"' +
                                    ' data-original="' + escapeAttr(reviewedContent) + '"' +
                                    ' data-new-content="' + escapeAttr(editedContent) + '">' +
                                    fieldResult.diff_html + '</div>' +
                                '</div>' +
                            '</div>';
                            insertFieldInOrder($fieldsList, newRowHtml, fieldResult.position);
                        } else {
                            // Legacy fallback: create separate original and suggestion items
                            var newFieldHtml = '<div class="field-item suggestion-box" data-field-id="' + fieldResult.field_id + '" data-position="' + fieldResult.position + '">' +
                                '<div class="field-header"><div class="field-name">' + safeFieldName + '</div></div>' +
                                '<div class="field-content note-content-display diff-content"' +
                                ' data-field-id="' + fieldResult.field_id + '"' +
                                ' data-position="' + fieldResult.position + '"' +
                                ' data-original="' + escapeAttr(reviewedContent) + '"' +
                                ' data-new-content="' + escapeAttr(editedContent) + '">' +
                                fieldResult.diff_html + '</div></div>';
                            
                            var $origContent = $noteCard.find('.original-content[data-field-id="' + fieldResult.field_id + '"]');
                            if (!$origContent.length) {
                                var newOrigHtml = '<div class="field-item">' +
                                    '<div class="field-header"><div class="field-name">' + safeFieldName + '</div></div>' +
                                    '<div class="field-content note-content-display original-content"' +
                                    ' data-field-id="' + fieldResult.field_id + '"' +
                                    ' data-content="' + escapeAttr(reviewedContent) + '"></div></div>';
                                insertFieldInOrder($noteCard.find('.original-side'), newOrigHtml, fieldResult.position);
                            }
                            
                            insertFieldInOrder($noteCard.find('.suggestion-side'), newFieldHtml, fieldResult.position);
                        }

                        $diffDiv = $noteCard.find('.diff-content[data-field-id="' + fieldResult.field_id + '"]');
                        // Cache the raw diff so processDiffField can re-process correctly
                        if ($diffDiv.length) { $diffDiv.data('raw-diff-html', fieldResult.diff_html); }
                    }
                    
                    if ($diffDiv.length) {
                        // Update the diff content and cache the raw diff for re-processing
                        $diffDiv.html(fieldResult.diff_html);
                        $diffDiv.data('raw-diff-html', fieldResult.diff_html);
                        
                        // Update data-field-id in case it changed
                        $diffDiv.attr('data-field-id', fieldResult.field_id);
                        $diffDiv.data('field-id', fieldResult.field_id);
                        
                        // Also update parent suggestion-box data-field-id
                        $diffDiv.closest('.suggestion-box').attr('data-field-id', fieldResult.field_id);
                        
                        // Get the edited content from the editor
                        var $editor = $panel.find('.edit-field-editor[data-position="' + fieldResult.position + '"]');
                        if ($editor.length) {
                            var editedContent;
                            try { editedContent = $editor.trumbowyg('html') || ''; } catch(e) { editedContent = ''; }
                            $diffDiv.data('new-content', editedContent);
                            $diffDiv.attr('data-new-content', editedContent);
                        }
                    }
                });
            }
            
            // Close the edit panel
            close(noteId);
            
            // Re-initialize just this note card to re-render split diff views
            SharedUI.initializeNoteCard($noteCard[0]);
            
            // Brief highlight to confirm success
            $noteCard.addClass('save-highlight');
            setTimeout(function() { $noteCard.removeClass('save-highlight'); }, 2500);

            return true;

        } catch (error) {
            console.error('Failed to save fields:', error);
            $status.html('<span class="text-danger"><i class="fa-solid fa-circle-exclamation"></i> Failed to save. Please try again.</span>');
            // Re-enable buttons only on error
            $saveBtn.prop('disabled', false).removeClass('loading').html(originalBtnHtml);
            $cancelBtn.prop('disabled', false);
            return false;
        }
        // Note: No finally block - buttons stay disabled during successful reload
    }

    // --- Private Functions ---

    /**
     * Renders the edit panel HTML structure.
     */
    function renderPanel($noteCard, response, commitId) {
        fieldHasMathMap.clear();
        const fields = response.fields;
        
        let fieldsHtml = '';
        
        if (!fields || fields.length === 0) {
            fieldsHtml = '<div class="edit-field-item"><div class="edit-field-header"><span class="edit-field-name">No fields found</span></div></div>';
        } else {
            fields.forEach((field) => {
                
                const hasChange = field.suggestion_content !== null && field.suggestion_content !== undefined;
                const isEmpty = !field.reviewed_content && !field.suggestion_content;
                
                // Determine the content to show in the editor
                const editorContent = hasChange 
                    ? field.suggestion_content 
                    : field.reviewed_content;
                
                // Build status badge
                let statusBadge = '';
                if (field.inherited) {
                    statusBadge = '<span class="field-status-badge inherited"><i class="fa-solid fa-link"></i> Inherited (Read-only)</span>';
                } else if (hasChange) {
                    statusBadge = '<span class="field-status-badge has-suggestion"><i class="fa-solid fa-pen"></i> Has suggestion</span>';
                } else if (field.has_other_suggestions) {
                    statusBadge = '<span class="field-status-badge other-suggestion"><i class="fa-solid fa-circle-info"></i> Other commits have changes</span>';
                } else if (isEmpty) {
                    statusBadge = '<span class="field-status-badge empty"><i class="fa-regular fa-circle"></i> Empty</span>';
                } else {
                    statusBadge = '<span class="field-status-badge unchanged"><i class="fa-solid fa-check"></i> Unchanged</span>';
                }

                const readOnlyClass = field.inherited ? 'inherited readonly' : '';

                // For non-inherited fields, render empty initially - content will be set via Trumbowyg after init
                // For inherited fields (read-only), we can safely show escaped content since no editor is initialized
                const initialContent = field.inherited ? escapeHtml(editorContent || '') : '';

                fieldsHtml += `
                    <div class="edit-field-item ${readOnlyClass}" data-position="${field.position}">
                        <div class="edit-field-header">
                            <span class="edit-field-name">${escapeHtml(field.name || 'Field ' + field.position)}</span>
                            ${statusBadge}
                        </div>
                        <div class="edit-field-editor"
                             data-position="${field.position}"
                             data-original-content="${escapeAttr(field.reviewed_content || '')}"
                             data-suggestion-content="${escapeAttr(field.suggestion_content || '')}"
                             data-has-suggestion="${String(hasChange)}"
                             data-editor-content="${escapeAttr(editorContent || '')}"
                             data-inherited="${String(field.inherited)}">${initialContent}</div>
                        <div class="mathjax-editor-preview" data-position="${field.position}" hidden>
                            <div class="mathjax-editor-preview-header">
                                <i class="fa-solid fa-square-root-variable" aria-hidden="true"></i>
                                <span>MathJax Preview</span>
                                <button type="button" class="mathjax-preview-expand-btn" title="Open MathJax preview in larger view" aria-label="Expand MathJax preview">
                                    <i class="fa-solid fa-magnifying-glass" aria-hidden="true"></i>
                                    <span>Expand</span>
                                </button>
                            </div>
                            <div class="mathjax-editor-preview-body note-content-display"></div>
                        </div>
                    </div>
                `;
            });
        }

        const mjxEnabled = Boolean(window.MathJaxEngine && window.MathJaxEngine.isEnabled());

        const panelHtml = `
            <div class="edit-drawer-overlay"></div>
            <div class="edit-all-fields-panel" data-commit-id="${commitId}" data-note-id="${response.note_id}" role="dialog" aria-modal="true" aria-labelledby="edit-panel-title-${response.note_id}" tabindex="-1">
                <div class="edit-panel-header">
                    <div>
                        <div class="edit-panel-title" id="edit-panel-title-${response.note_id}">
                            <i class="fa-solid fa-pen" aria-hidden="true"></i>
                            <span>Edit Fields</span>
                        </div>
                        <div class="edit-panel-hint">Note #${response.note_id} &middot; Commit #${commitId}</div>
                    </div>
                    <div class="edit-panel-header-actions">
                        <button type="button" class="mathjax-toggle-btn mathjax-toggle-btn-light ${mjxEnabled ? 'active' : ''}" aria-pressed="${String(mjxEnabled)}" title="Toggle MathJax preview" hidden>
                            <i class="fa-solid fa-square-root-variable" aria-hidden="true"></i>
                            <span>MathJax</span>
                        </button>
                        <button type="button" class="edit-panel-close cancel-all-fields-btn" data-note-id="${response.note_id}" title="Close" aria-label="Close">
                            <i class="fa-solid fa-xmark" aria-hidden="true"></i>
                        </button>
                    </div>
                </div>
                <div class="edit-fields-container">
                    ${fieldsHtml}
                </div>
                <div class="edit-panel-footer">
                    <div class="edit-panel-status"></div>
                    <div class="edit-panel-actions">
                        <button type="button" class="modern-btn btn-secondary cancel-all-fields-btn" data-note-id="${response.note_id}">
                            Cancel
                        </button>
                        <button type="button" class="modern-btn btn-success save-all-fields-btn" data-note-id="${response.note_id}">
                            <i class="fa-solid fa-check" aria-hidden="true"></i> Save
                        </button>
                    </div>
                </div>
            </div>
        `;

        // Remove any existing drawer first
        $('.edit-drawer-overlay, .edit-all-fields-panel').remove();
        // Append to body as a drawer overlay
        $('body').append(panelHtml);

        const $panel = $('.edit-all-fields-panel');
        $panel.find('.edit-field-editor').each(function() {
            const $ed = $(this);
            const pos = $ed.data('position');
            if (pos !== undefined) {
                const { hasMath } = extractFieldPreviewData($ed);
                fieldHasMathMap.set(String(pos), hasMath);
            }
        });
        syncPanelToggleVisibility($panel);

        // Close on overlay click or Escape key
        $('.edit-drawer-overlay').on('click', () => {
            if (activePanel) close(activePanel.noteId);
        });
        $(document).off('keydown.fieldEditPanelDrawer').on('keydown.fieldEditPanelDrawer', (event) => {
            if (
                event.key === 'Escape' &&
                activePanel &&
                !$(event.target).closest('.trumbowyg-modal, dialog[open]').length &&
                !document.querySelector('dialog[open]')
            ) {
                close(activePanel.noteId);
            }
        });
    }

    /**
     * Initializes Trumbowyg editors for all editable fields.
     */
    async function initializeEditors($panel, noteId) {
        // Verify Trumbowyg is available
        if (typeof $.fn.trumbowyg !== 'function') {
            console.error('Trumbowyg is not loaded. Cannot initialize editors.');
            return;
        }

        const $editors = $panel.find('.edit-field-editor:not([data-inherited="true"])');
        
        if ($editors.length === 0) {
            console.warn('No editable fields found in panel');
            updateAllMathJaxPreviews();
            return;
        }

        await Promise.all(
            $editors.map(function() {
                const $editor = $(this);
                return setupFieldEditor($editor, noteId).catch(error => {
                    const position = $editor.data('position');
                    console.error(`Failed to initialize editor for position ${position}:`, error);
                    $editor.html('<p class="text-danger">Error initializing editor.</p>').addClass('border border-danger');
                });
            }).get()
        );

        updateAllMathJaxPreviews();
    }

    /**
     * Sets up a single field editor
     * Content is set via .html() BEFORE initializing Trumbowyg.
     */
    async function setupFieldEditor($editor, noteId) {
        // Read raw attribute strings so jQuery .data() never coerces numbers/JSON
        const editorContent = String($editor.attr('data-editor-content') || '');
        
        const unescapedContent = HtmlDiffUtils.unescapeHtml(editorContent);
        
        // Prepare content for editor: strip diff markers and image wrappers
        const preparedContent = prepareContentForEditor(unescapedContent);
        
        $editor.html(preparedContent);
        
        // Get baseline for paragraph cleanup; preserve block wrappers already present in the editor content
        const originalAttr = $editor.attr('data-original-content') || '';
        let baseline = unescapedContent;
        if (!/<(p|div)[\s>]/i.test(unescapedContent) && originalAttr) {
            try {
                baseline = HtmlDiffUtils.unescapeHtml(String(originalAttr));
            } catch (error) {
                // Fall back to unescaped content
            }
        }
        $editor.data('paragraph-cleanup-baseline', baseline);
        
        // Pre-fetch images before editor init
        await prefetchImagesInElement($editor, noteId);
        
        return attachTrumbowyg($editor);
    }

    /**
     * Prepares HTML content for the editor by stripping diff markers and image wrappers.
     * @param {string} htmlContent - The HTML content to prepare
     * @returns {string} - The prepared HTML
     */
    function prepareContentForEditor(htmlContent) {
        if (typeof htmlContent !== 'string') {
            return '';
        }

        const parser = new DOMParser();
        const doc = parser.parseFromString(htmlContent, 'text/html');
        const body = doc.body;

        // Remove <ins data-diff> and <del data-diff> diff markers, keeping their content
        // User-authored <ins>/<del> without data-diff are preserved
        body.querySelectorAll('ins[data-diff], del[data-diff]').forEach(el => {
            el.replaceWith(...el.childNodes);
        });

        // Remove char-level diff highlight spans
        body.querySelectorAll('[data-diff-char]').forEach(el => {
            el.replaceWith(...el.childNodes);
        });

        // Remove image diff wrappers, keeping the image
        body.querySelectorAll('span.img-diff-wrapper').forEach(wrapper => {
            const img = wrapper.querySelector('img');
            if (img) {
                wrapper.replaceWith(img);
            } else {
                wrapper.remove();
            }
        });

        return body.innerHTML;
    }

    /**
     * Reads, paragraph-normalizes, and cleans the current HTML from a field editor.
     */
    function getNormalizedEditorContent($editor, cleanupBaseline) {
        const position = parseInt($editor.data('position'), 10);
        let currentContent;
        try {
            currentContent = $editor.trumbowyg('html') || '';
        } catch (e) {
            console.error('Failed to get trumbowyg html for position ' + position + ':', e);
            currentContent = $editor.html() || '';
        }

        currentContent = stripParagraphTags(currentContent, cleanupBaseline);
        return cleanHtmlForSave(currentContent);
    }

    /**
     * Attaches Trumbowyg to a field element.
     */
    function attachTrumbowyg($editor) {
        return new Promise((resolve, reject) => {
            try {
                $editor.trumbowyg(buildTrumbowygOptions($editor)).on('tbwinit', () => {
                    installEnterKeyHandler($editor);
                    installParagraphCleanup($editor);
                    const cleanupBaseline = $editor.data('paragraph-cleanup-baseline') || '';
                    $editor.data('initial-normalized-content', getNormalizedEditorContent($editor, cleanupBaseline));
                    // Accessibility: add ARIA attributes to contenteditable area and custom MathJax buttons
                    var fieldName = $editor.attr('data-field-name') || $editor.attr('id') || 'Field';
                    var $box = $editor.closest('.trumbowyg-box');
                    $box.find('.trumbowyg-editor')
                        .attr('role', 'textbox')
                        .attr('aria-multiline', 'true')
                        .attr('aria-label', fieldName + ' editor');
                    $box.find('.trumbowyg-mathjaxInline-button')
                        .attr('aria-label', 'Insert inline MathJax');
                    $box.find('.trumbowyg-mathjaxDisplay-button')
                        .attr('aria-label', 'Insert centered MathJax');

                    var pos = $editor.data('position');
                    $editor.off('.mathjaxPreview').on('tbwchange.mathjaxPreview tbwpaste.mathjaxPreview input.mathjaxPreview', function() {
                        scheduleMathJaxPreview(pos);
                    });
                    resolve();
                });
            } catch (error) {
                reject(error);
            }
        });
    }

    /**
     * Pre-fetches images within an element before editor initialization.
     */
    async function prefetchImagesInElement($element, noteId) {
        // Ensure noteId is a string - the API expects context_id as a string
        const context = { type: 'note', id: String(noteId) };
        const fetchPromises = [];
        
        $element.find('img').each(function() {
            const $img = $(this);
            const currentSrc = $img.attr('src') || '';
            
            // Check for existing data-filename first, then use src if it looks like a local filename
            const existingFilename = $img.attr('data-filename') || $img.data('filename');
            const filename = existingFilename || 
                (currentSrc && !currentSrc.startsWith('http') && !currentSrc.startsWith('data:') && currentSrc.includes('.') ? currentSrc : null);
            
            if (filename) {
                // Store filename in data attribute for later restoration
                $img.attr('data-filename', filename);
                $img.attr('src', '/static/images/click_to_show.webp');
                
                fetchPromises.push(
                    ApiService.getPresignedImageUrl(filename, context.type, context.id)
                        .then(result => {
                            if (result && result.presigned_url) {
                                $img.attr('src', result.presigned_url);
                            } else {
                                console.warn(`Failed to pre-fetch image ${filename} for editor: ${result?.error || 'No URL'}`);
                                $img.attr('src', '/static/images/placeholder-error.png');
                                $img.addClass('fetch-error');
                            }
                        })
                        .catch(error => {
                            console.error(`Error pre-fetching image ${filename} for editor:`, error);
                            $img.attr('src', '/static/images/placeholder-error.png');
                            $img.addClass('fetch-error');
                        })
                );
            } else if (currentSrc.startsWith('/static/images/click_to_show')) {
                // Image without filename that's still showing placeholder
                $img.attr('src', '/static/images/placeholder-error.png');
                $img.addClass('fetch-error');
            }
        });
        
        await Promise.all(fetchPromises);
    }

    /**
     * Installs Enter key handler to insert <br> instead of <p> tags.
     * Anki fields typically don't use paragraph tags.
     */
    function installEnterKeyHandler($editor) {
        $editor.off('keydown.fieldEditPanel').on('keydown.fieldEditPanel', function(event) {
            if (event.key !== 'Enter' || event.shiftKey || event.isComposing || event.keyCode === 229) {
                return;
            }

            const selection = window.getSelection();
            if (!selection || selection.rangeCount === 0) {
                return;
            }

            const range = selection.getRangeAt(0);
            const anchorNode = range.commonAncestorContainer;
            const anchorEl = anchorNode.nodeType === Node.ELEMENT_NODE ? anchorNode : anchorNode.parentElement;
            if (anchorEl) {
                const listAncestor = anchorEl.closest('li, ul, ol');
                if (listAncestor && this.contains(listAncestor)) {
                    return;
                }
            }

            event.preventDefault();
            event.stopPropagation();

            const br = document.createElement('br');
            const zws = document.createTextNode('\u200B'); // Zero-width space for cursor positioning

            range.deleteContents();
            range.insertNode(br);
            range.setStartAfter(br);
            range.insertNode(zws);

            range.setStartAfter(br);
            range.collapse(true);
            selection.removeAllRanges();
            selection.addRange(range);

            $editor.trigger('tbwchange');
        });
    }

    /**
     * Installs paragraph cleanup to strip unwanted <p> and <div> wrappers.
     * Runs on paste and blur events.
     */
    function installParagraphCleanup($editor) {
        $editor.off(PARAGRAPH_CLEANUP_EVENTS);

        let isCleaning = false;
        const cleanup = () => {
            if (isCleaning) {
                return;
            }

            let currentHtml;
            try {
                currentHtml = $editor.trumbowyg('html');
            } catch (error) {
                return;
            }

            const baseline = $editor.data('paragraph-cleanup-baseline') || '';
            const stripped = stripParagraphTags(currentHtml, baseline);
            if (stripped === currentHtml) {
                return;
            }

            const instance = $editor.data('trumbowyg');
            const editorBody = instance && instance.$ed ? instance.$ed : null;
            const editingElement = editorBody && editorBody.length ? editorBody[0] : null;
            const shouldPreserveSelection = editingElement && document.activeElement === editingElement;
            const previousScrollTop = editorBody ? editorBody.scrollTop() : null;

            if (shouldPreserveSelection && instance && typeof instance.saveRange === 'function') {
                try {
                    instance.saveRange();
                } catch (error) {
                    // Ignore
                }
            }

            isCleaning = true;
            try {
                $editor.trumbowyg('html', stripped);
            } finally {
                isCleaning = false;
            }

            if (editorBody && previousScrollTop !== null) {
                editorBody.scrollTop(previousScrollTop);
            }

            if (shouldPreserveSelection && instance && typeof instance.restoreRange === 'function') {
                try {
                    instance.restoreRange();
                } catch (error) {
                    if (editingElement && typeof editingElement.focus === 'function') {
                        editingElement.focus();
                    }
                }
            }
        };

        $editor.on(PARAGRAPH_CLEANUP_EVENTS, cleanup);
        // Run cleanup immediately in case content was already set
        cleanup();
    }

    /**
     * Strips paragraph (<p>) and <div> tags from content if the original didn't have them.
     * Preserves block-level structures like tables, lists, etc.
     */
    function stripParagraphTags(content, originalContent = '') {
        // Ensure both params are strings
        if (content == null || typeof content !== 'string') {
            return '';
        }
        // Safely convert originalContent to string
        const safeOriginal = (originalContent == null) ? '' : String(originalContent);

        const trimmedContent = content.trim();
        const trimmedOriginal = safeOriginal.trim();

        if (!trimmedContent) {
            return '';
        }

        // Don't strip if content has block-level elements (tables, lists, etc.)
        const blockLevelPattern = /<(ul|ol|li|table|thead|tbody|tfoot|tr|td|th|blockquote|pre|code|section|article|header|footer|nav|figure|h[1-6])/i;
        if (blockLevelPattern.test(trimmedContent)) {
            return trimmedContent;
        }

        // If original content had paragraph/div wrappers, keep them
        const originalHadBlockWrappers = /<(p|div)[\s>]/i.test(trimmedOriginal);

        const parser = new DOMParser();
        const doc = parser.parseFromString(`<div>${trimmedContent}</div>`, 'text/html');
        const container = doc.body.firstChild || doc.body;

        const ELEMENT_NODE = typeof Node !== 'undefined' ? Node.ELEMENT_NODE : 1;
        const TEXT_NODE = typeof Node !== 'undefined' ? Node.TEXT_NODE : 3;

        const segments = [];
        let sawParagraphLikeWrapper = false;

        Array.from(container.childNodes).forEach(node => {
            const isBareParagraphOrDiv =
                node.nodeType === ELEMENT_NODE &&
                (node.tagName === 'P' || node.tagName === 'DIV') &&
                (!node.attributes || node.attributes.length === 0);

            if (isBareParagraphOrDiv) {
                sawParagraphLikeWrapper = true;
                const inner = node.innerHTML.trim();
                if (inner) {
                    segments.push(inner);
                }
            } else {
                const asString = node.nodeType === TEXT_NODE ? node.textContent : node.outerHTML;
                if (asString && asString.trim()) {
                    segments.push(asString.trim());
                }
            }
        });

        // If original had block wrappers or we didn't see any, keep as-is
        if (!sawParagraphLikeWrapper || originalHadBlockWrappers) {
            return trimmedContent;
        }

        if (!segments.length) {
            return '';
        }

        // Join segments with <br> instead of paragraph breaks
        let sanitised = segments.join('<br>');
        sanitised = sanitised
            .replace(/(<br>\s*){2,}/gi, '<br>')
            .replace(/^<br>\s*/i, '')
            .replace(/\s*<br>$/i, '')
            .trim();

        return sanitised;
    }

    /**
     * Collects all modified fields from the panel.
     */
    function collectModifiedFields($panel) {
        const modified = [];
        
        $panel.find('.edit-field-editor:not([data-inherited="true"])').each(function() {
            const $editor = $(this);
            const position = parseInt($editor.data('position'), 10);
            
            // Read raw attribute strings so jQuery .data() never coerces numbers/JSON
            const originalContent = String($editor.attr('data-original-content') || '');
            const suggestionContent = String($editor.attr('data-suggestion-content') || '');
            
            let cleanupBaseline = $editor.data('paragraph-cleanup-baseline');
            cleanupBaseline = cleanupBaseline == null ? '' : String(cleanupBaseline);
            
            const currentContent = getNormalizedEditorContent($editor, cleanupBaseline);

            // Guard against submitting untouched fields if Trumbowyg/DOM normalization altered markup
            const initialNormalized = $editor.data('initial-normalized-content');
            if (initialNormalized !== undefined && currentContent === initialNormalized) {
                return;
            }
            
            // Determine what the "comparison baseline" should be - what's already in this commit's suggestion
            const hasSuggestion = $editor.attr('data-has-suggestion') === 'true';
            const comparisonBaseline = hasSuggestion ? suggestionContent : originalContent;
            
            // Normalize comparison baseline the same way we normalize current content
            const normalizedBaseline = cleanHtmlForSave(HtmlDiffUtils.unescapeHtml(comparisonBaseline));
            
            // Check if content has changed from the baseline
            if (currentContent !== normalizedBaseline) {
                modified.push({
                    position: position,
                    content: currentContent
                });
            }
        });
        
        return modified;
    }



    /**
     * Cleans HTML before saving - restores image filenames from data attributes,
     * removes placeholder images, strips trailing <br> tags.
     */
    function cleanHtmlForSave(trumbowygHtml) {
        if (typeof trumbowygHtml !== 'string') {
            return '';
        }

        const parser = new DOMParser();
        const doc = parser.parseFromString(trumbowygHtml, 'text/html');
        const body = doc.body;

        // Defensive cleanup: unwrap any MathJax rendered spans/SVGs so raw TeX is always preserved
        body.querySelectorAll('[data-mathjax-raw]').forEach(el => {
            const raw = el.getAttribute('data-mathjax-raw') || '';
            const parts = raw.includes('\uE000MJXBR\uE001')
                ? raw.split('\uE000MJXBR\uE001')
                : raw.split(/<br\s*\/?>/i);
            const frag = doc.createDocumentFragment();
            for (let i = 0; i < parts.length; i++) {
                if (parts[i]) {
                    frag.appendChild(doc.createTextNode(parts[i]));
                }
                if (i < parts.length - 1) {
                    frag.appendChild(doc.createElement('br'));
                }
            }
            el.replaceWith(frag);
        });
        body.querySelectorAll('mjx-container, svg[data-mathjax-svg]').forEach(el => el.remove());

        body.querySelectorAll('img').forEach(img => {
            const filename = img.dataset.filename;
            const currentSrc = img.getAttribute('src') || '';

            if (filename) {
                // Restore original filename as src
                const alt = img.getAttribute('alt');
                img.setAttribute('src', filename);
                // Remove all attributes except src, alt
                Array.from(img.attributes).forEach(attr => {
                    if (!['src', 'alt', 'data-filename'].includes(attr.name)) {
                        img.removeAttribute(attr.name);
                    }
                });
                img.removeAttribute('data-filename');
                if (alt) {
                    img.setAttribute('alt', alt);
                }
            } else if (currentSrc.includes('placeholder-error.png') || currentSrc.includes('click_to_show.webp')) {
                // Remove placeholder images
                console.warn('Removing placeholder image during save:', currentSrc);
                img.remove();
            } else if (currentSrc.startsWith('data:image/') && currentSrc.length > 10000) {
                // Remove large data URI images
                console.warn('Removing large data URI image during save.');
                img.remove();
            } else if (!currentSrc) {
                // Remove images without src
                img.remove();
            } else {
                // Keep external URLs but clean attributes
                const alt = img.getAttribute('alt');
                Array.from(img.attributes).forEach(attr => {
                    if (!['src', 'alt'].includes(attr.name)) {
                        img.removeAttribute(attr.name);
                    }
                });
                if (alt) {
                    img.setAttribute('alt', alt);
                }
            }
        });

        // Strip trailing <br> tags and trim
        let cleanedHtml = body.innerHTML.replace(/(<br\s*\/?>\s*)+$/, '').trim();
        
        // Also clean zero-width spaces
        cleanedHtml = cleanedHtml.replace(/\u200B/g, '');
        
        return cleanedHtml;
    }

    /**
     * Inserts a new field-item HTML into a side container (original-side or suggestion-side)
     * in the correct position order, based on the position of existing field items.
     * @param {jQuery} $side - The .original-side or .suggestion-side element
     * @param {string} fieldHtml - The HTML string to insert
     * @param {number} position - The field position to insert at
     */
    function insertFieldInOrder($side, fieldHtml, position) {
        var $existingItems = $side.children('.field-diff-row, .field-item, .suggestion-box');
        var inserted = false;
        
        $existingItems.each(function() {
            // Try to determine position from direct data attributes or child diff/content elements
            var $item = $(this);
            var $content = $item.find('.diff-content, .original-content, .current-content').first();
            var existingPos = $content.length ? parseInt($content.data('position'), 10) : NaN;
            
            // Fallback: try the item's own data position
            if (isNaN(existingPos)) {
                existingPos = parseInt($item.data('position'), 10);
            }
            
            if (!isNaN(existingPos) && existingPos > position) {
                $item.before(fieldHtml);
                inserted = true;
                return false; // break
            }
        });
        
        if (!inserted) {
            // Append after the last field item, after .content-header, or directly to container
            if ($existingItems.length) {
                $existingItems.last().after(fieldHtml);
            } else if ($side.find('.content-header').length) {
                $side.find('.content-header').after(fieldHtml);
            } else {
                $side.append(fieldHtml);
            }
        }
    }

    /**
     * Shows an error message in the drawer panel status area.
     */
    function showError(message) {
        const $status = $('.edit-all-fields-panel .edit-panel-status');
        if ($status.length) {
            $status.html('<span class="text-danger"><i class="fa-solid fa-triangle-exclamation"></i> ' + escapeHtml(message) + '</span>');
            setTimeout(() => $status.text(''), 5000);
        }
    }

    /**
     * Escapes HTML for safe insertion.
     */
    function escapeHtml(text) {
        if (!text) return '';
        const div = document.createElement('div');
        div.textContent = text;
        return div.innerHTML;
    }

    /**
     * Escapes for use in HTML attributes.
     */
    function escapeAttr(text) {
        if (!text) return '';
        return text
            .replace(/&/g, '&amp;')
            .replace(/"/g, '&quot;')
            .replace(/'/g, '&#39;')
            .replace(/</g, '&lt;')
            .replace(/>/g, '&gt;');
    }

    // --- Event Handlers ---

    const UNSAFE_PREVIEW_TAGS = 'script, style, iframe, object, embed, link, meta, base, form, svg, math, template, noscript, portal, frame, frameset';
    const PREVIEW_URL_ATTRS = new Set(['href', 'src', 'xlink:href', 'formaction', 'action', 'poster', 'data', 'cite']);

    function isSafePreviewUrl(rawUrl) {
        const normalized = String(rawUrl || '').replace(/[\u0000-\u0020]+/g, '').toLowerCase();
        if (!normalized) return true;
        if (!/^[a-z][a-z0-9+.-]*:/.test(normalized)) {
            return true;
        }
        return (
            normalized.startsWith('http:') ||
            normalized.startsWith('https:') ||
            normalized.startsWith('mailto:') ||
            normalized.startsWith('tel:') ||
            /^data:image\/(?:png|jpeg|jpg|gif|webp|avif)[;,]/i.test(normalized)
        );
    }

    /**
     * Strips dangerous tags, event handlers, inline style attributes, and unsafe URLs
     * when populating the live preview container.
     */
    function sanitizePreviewHtml(html) {
        if (typeof html !== 'string' || !html) return '';
        const parser = new DOMParser();
        const doc = parser.parseFromString(html, 'text/html');
        const body = doc.body;
        body.querySelectorAll(UNSAFE_PREVIEW_TAGS).forEach(el => el.remove());
        body.querySelectorAll('*').forEach(el => {
            Array.from(el.attributes).forEach(attr => {
                const name = attr.name.toLowerCase();
                if (name.startsWith('on') || name === 'style' || name === 'srcdoc' || name === 'xmlns') {
                    el.removeAttribute(attr.name);
                } else if (PREVIEW_URL_ATTRS.has(name) && !isSafePreviewUrl(attr.value)) {
                    el.removeAttribute(attr.name);
                }
            });
        });
        return body.innerHTML;
    }

    function scheduleMathJaxPreview(pos) {
        if (pos === undefined || pos === null) return;
        const key = String(pos);
        if (previewTimers.has(key)) {
            clearTimeout(previewTimers.get(key));
        }
        const timerId = setTimeout(() => {
            previewTimers.delete(key);
            updateMathJaxPreview(pos);
        }, 150);
        previewTimers.set(key, timerId);
    }

    function extractFieldPreviewData($editor) {
        let rawHtml = '';
        if ($editor.attr('data-inherited') === 'true') {
            rawHtml = HtmlDiffUtils.unescapeHtml(String($editor.attr('data-editor-content') || ''));
        } else if ($editor.data('trumbowyg')) {
            try {
                rawHtml = $editor.trumbowyg('html') || '';
            } catch (_) {
                rawHtml = $editor.html() || '';
            }
        } else {
            rawHtml = HtmlDiffUtils.unescapeHtml(String($editor.attr('data-editor-content') || ''));
        }

        const prepared = prepareContentForEditor(rawHtml).replace(/\u200B/g, '');
        const safeHtml = sanitizePreviewHtml(prepared);
        const tempDoc = new DOMParser().parseFromString(safeHtml, 'text/html');

        let hasMath = false;
        if (window.MathJaxEngine) {
            if (typeof window.MathJaxEngine.hasRenderableMath === 'function') {
                hasMath = Boolean(window.MathJaxEngine.hasRenderableMath(tempDoc.body));
            } else if (typeof window.MathJaxEngine.containsMathDelimiters === 'function') {
                tempDoc.body.querySelectorAll('br').forEach(br => br.replaceWith(tempDoc.createTextNode('\n')));
                const textWithLinebreaks = tempDoc.body.textContent || '';
                hasMath = Boolean(window.MathJaxEngine.containsMathDelimiters(textWithLinebreaks));
            }
        }

        return { safeHtml, hasMath };
    }

    function syncPanelToggleVisibility($panel) {
        let anyFieldHasMath = false;
        for (const hasMath of fieldHasMathMap.values()) {
            if (hasMath) {
                anyFieldHasMath = true;
                break;
            }
        }
        const $targetPanel = ($panel && $panel.length) ? $panel : $('.edit-all-fields-panel');
        const btn = $targetPanel.find('.mathjax-toggle-btn')[0];
        if (btn) {
            btn.hidden = !anyFieldHasMath;
        }
    }

    function updateMathJaxPreview(pos) {
        if (!activePanel) return;
        const $panel = $('.edit-all-fields-panel');
        if (!$panel.length) return;
        const $preview = $panel.find('.mathjax-editor-preview[data-position="' + pos + '"]');
        if (!$preview.length) return;

        const previewEl = $preview[0];
        const previewBody = previewEl.querySelector('.mathjax-editor-preview-body');

        const $editor = $panel.find('.edit-field-editor[data-position="' + pos + '"]');
        if (!$editor.length) return;

        const { safeHtml, hasMath } = extractFieldPreviewData($editor);

        fieldHasMathMap.set(String(pos), hasMath);
        syncPanelToggleVisibility($panel);

        if (!window.MathJaxEngine || !window.MathJaxEngine.isEnabled() || !hasMath) {
            previewEl.hidden = true;
            if (previewBody) previewBody.textContent = '';
            return;
        }

        previewEl.hidden = false;
        if (previewBody) {
            previewBody.innerHTML = safeHtml;
            window.MathJaxEngine.renderInElement(previewBody);
        }
    }

    function updateAllMathJaxPreviews() {
        if (!activePanel) return;
        const $panel = $('.edit-all-fields-panel');
        if (!$panel.length) return;
        $panel.find('.edit-field-editor').each(function() {
            const pos = $(this).data('position');
            if (pos !== undefined) {
                updateMathJaxPreview(pos);
            }
        });
    }

    document.addEventListener('mathjax:toggled', function() {
        if (activePanel) {
            updateAllMathJaxPreviews();
        }
    });

    // Delegate click events for panel buttons
    $(document).on('click', '.save-all-fields-btn', function(e) {
        e.preventDefault();
        const noteId = $(this).data('note-id');
        save(noteId);
    });

    $(document).on('click', '.cancel-all-fields-btn', function(e) {
        e.preventDefault();
        const noteId = $(this).data('note-id');
        close(noteId);
    });

    $(document).on('click', '.mathjax-preview-expand-btn', function(e) {
        e.preventDefault();
        const previewEl = this.closest ? this.closest('.mathjax-editor-preview') : null;
        const previewBody = previewEl ? previewEl.querySelector('.mathjax-editor-preview-body') : null;
        if (previewBody && window.MathJaxEngine && typeof window.MathJaxEngine.openZoomForContainer === 'function') {
            window.MathJaxEngine.openZoomForContainer(previewBody);
        }
    });

    // --- Public Interface ---
    return {
        open: open,
        close: close,
        save: save,
        isActive: () => activePanel !== null,
        getActiveNoteId: () => activePanel ? activePanel.noteId : null
    };
})();
