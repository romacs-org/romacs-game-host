;;; romacs-game.el --- Personal game controls  -*- lexical-binding: t; -*-

(require 'seq)
(require 'isolate)

(defgroup romacs-game nil
  "Application-specific key bindings for games."
  :group 'applications)

(defcustom romacs-game-key-profiles
  '((hoi4 ("C-f" . right) ("C-b" . left) ("C-n" . down) ("C-p" . up))
    (doom ("C-f" . right) ("C-b" . left) ("C-n" . down) ("C-p" . up)))
  "Control chords and directional keys by game.
Each game has an alist mapping C-letter strings to arrow symbols.
The game adapter determines when the profile takes effect."
  :type '(alist :key-type symbol
                :value-type (alist :key-type string :value-type (choice (const left)
                                                                       (const right)
                                                                       (const up)
                                                                       (const down)))))

(defun romacs-game--validate (bindings)
  (let ((case-fold-search nil) (seen (make-hash-table :test #'equal)))
    (unless (and bindings (proper-list-p bindings))
      (user-error "A game needs a list of key bindings"))
    (dolist (entry bindings)
      (unless (and (consp entry) (stringp (car entry))
                   (string-match-p "\\`C-[a-z]\\'" (car entry))
                   (memq (cdr entry) '(right left down up)))
        (user-error "Expected a Control chord and an arrow, got %S" entry))
      (when (gethash (car entry) seen)
        (user-error "Duplicate game key %s" (car entry)))
      (puthash (car entry) t seen))
    bindings))

(defun romacs-game-bindings (game)
  "Return the validated key bindings for GAME, a profile symbol."
  (let ((profile (assq game romacs-game-key-profiles)))
    (unless profile (user-error "No key profile for %s" game))
    (romacs-game--validate (cdr profile))))

(defun romacs-game-set-keys (game bindings)
  "Set GAME's BINDINGS for subsequent uses in this session.
For persistent changes put this call in your init or customize
`romacs-game-key-profiles'.  No running application is changed."
  (unless (and game (symbolp game)) (user-error "Expected a game symbol"))
  (let ((new (cons game (copy-tree (romacs-game--validate bindings)))))
    (setq romacs-game-key-profiles
          (cons new (assq-delete-all game (copy-sequence romacs-game-key-profiles))))))

(defun romacs-game-key-remaps (game)
  "Translate GAME to physical remaps for Romacs surface clients.
Reserve both Control keys for chords, so Control itself never fires
a separate action.  The client owns held keys, their release and reset."
  (append '(("ControlLeft") ("ControlRight"))
          (mapcar (lambda (entry)
                    (cons (list 'control (concat "Key" (upcase (substring (car entry) 2))))
                          (concat "Arrow" (capitalize (symbol-name (cdr entry))))))
                  (romacs-game-bindings game))))

(defvar romacs-doom-key-remaps)

(defun romacs-game--doom-owned-p (entry)
  (or (member (car entry) '("ControlLeft" "ControlRight"))
      (and (consp (car entry)) (eq (caar entry) 'control)
           (equal (length (car entry)) 2)
           (member (cdr entry) '("ArrowUp" "ArrowDown" "ArrowLeft" "ArrowRight")))))

;;;###autoload
(defun romacs-game-apply-doom-keys ()
  "Use the Doom profile in this Doom buffer, including from its mode hook.
This reserves Control for chords.  Use F or the mouse to fire."
  (interactive)
  (unless (derived-mode-p 'romacs-doom-mode) (user-error "Select a Doom buffer"))
  (let ((rules (romacs-game-key-remaps 'doom)))
    (when (seq-some (lambda (r) (member (car r) '((control "KeyC") (control "KeyG")
                                                  (control "KeyX")))) rules)
      (user-error "Doom reserves C-c, C-g and C-x for Romacs"))
    (setq-local romacs-doom-key-remaps
                (append rules (seq-remove #'romacs-game--doom-owned-p romacs-doom-key-remaps)))))

(defconst romacs-game--directory
  (file-name-directory (or load-file-name buffer-file-name (locate-library "romacs-game"))))
(declare-function romacs-game-hoi4-export "romacs-game-hoi4" (game-dir destination bindings))

;;;###autoload
(defun romacs-game-export-hoi4 (game-dir destination)
  "Build a local control mod from GAME-DIR in a new directory DESTINATION.
Return the worker future.
Select the folder containing hoi4.exe.  This does not install or activate it."
  (interactive (list (read-directory-name "Hearts of Iron IV folder: " nil nil t)
                     (read-file-name "New directory for the mod: " nil nil nil "romacs-hoi4")))
  (let ((job (isolate-spawn
              '(lambda (reader dir output keys)
                 (require 'romacs-game-hoi4 reader)
                 (romacs-game-hoi4-export dir output keys))
              (expand-file-name "romacs-game-hoi4.el" romacs-game--directory)
              (expand-file-name game-dir) (expand-file-name destination)
              (romacs-game-bindings 'hoi4))))
    (isolate-on-done
     job (lambda (done)
           (condition-case err
               (message "Exported HOI4 controls to %s" (isolate-await done))
             (error (message "HOI4 export failed: %s" (error-message-string err))))))
    job))

(provide 'romacs-game)
;;; romacs-game.el ends here
