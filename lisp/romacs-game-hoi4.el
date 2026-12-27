;;; romacs-game-hoi4.el --- Export a local HOI4 camera mod  -*- lexical-binding: t; -*-

(require 'seq)

(declare-function romacs-game-bindings "romacs-game" (game))

(defconst romacs-game-hoi4--arrows '(up down left right))

(defconst romacs-game-hoi4--descriptor
  "name=\"Romacs Camera\"\nversion=\"1.0\"\nsupported_version=\"1.20.*\"\n")

(defun romacs-game-hoi4--chords (bindings)
  "Validate BINDINGS and match selected chords, shifted variants and prefixes."
  (let ((case-fold-search nil))
    (unless (and (equal (proper-list-p bindings) 4)
                 (seq-every-p (lambda (item)
                                (and (consp item) (stringp (car item))
                                     (string-match-p "\\`C-[a-z]\\'" (car item))))
                              bindings)
                 (= (length (seq-uniq (mapcar #'car bindings))) 4)
                 (seq-set-equal-p (mapcar #'cdr bindings) romacs-game-hoi4--arrows))
      (user-error "HOI4 needs four distinct C-letter keys, one per arrow")))
  (concat "\\bctrl[ \t]*\\+[ \t]*\\(?:shift[ \t]*\\+[ \t]*\\)?["
          (mapconcat (lambda (item) (substring (car item) 2)) bindings "") "]\\b"))

(defun romacs-game-hoi4--profile (bindings)
  (mapconcat
   (lambda (binding)
     (let ((direction (symbol-name (cdr binding))))
       (format "camera_pan_%s={ primary=\"ctrl+%s\" secondary=\"%s\" }\n"
               direction (substring (car binding) 2) (upcase direction))))
   bindings ""))

(defun romacs-game-hoi4--read (file)
  (with-temp-buffer
    (set-buffer-multibyte nil)
    (insert-file-contents-literally file)
    (buffer-string)))

(defun romacs-game-hoi4--check-version (game)
  (let* ((file (expand-file-name "launcher-settings.json" game))
         (settings (json-parse-string (romacs-game-hoi4--read file) :object-type 'plist))
         (version (plist-get settings :rawVersion)))
    (unless (and (equal (plist-get settings :gameId) "hoi4")
                 (stringp version)
                 (string-match-p "\\`1\\.20\\(?:\\.[0-9]+\\)*\\'" version))
      (user-error "Expected HOI4 1.20 in %s" game))))

(defun romacs-game-hoi4--check-camera (text)
  (let ((case-fold-search nil)
        (layout (concat "^[ \t]*camera_pan_%s[ \t]*=[ \t]*{[ \r\n\t]*"
                        "primary[ \t]*=[ \t]*\"%s\"[ \t\r\n]*}[ \t\r]*$")))
    (dolist (arrow romacs-game-hoi4--arrows)
      (let ((definition (format layout arrow (upcase (symbol-name arrow)))))
        (unless (string-match-p definition text)
          (user-error "Unexpected HOI4 camera definition for %s" arrow))))))

(defun romacs-game-hoi4--check-keys (game chords)
  (let* ((dir (expand-file-name "keybinds" game))
         (base (expand-file-name "00_keybinds.txt" dir))
         (files (directory-files-recursively dir "\\.[tT][xX][tT]\\'")))
    (unless (member base files) (user-error "Missing HOI4 00_keybinds.txt"))
    (dolist (file files)
      (let* ((text (replace-regexp-in-string "#.*" "" (romacs-game-hoi4--read file)))
             (cameras (cdr (split-string text "\\bcamera_pan_"))))
        (when (string-match chords text)
          (user-error "Conflicting %s in %s" (match-string 0 text) file))
        (unless (= (length cameras) (if (equal file base) (length romacs-game-hoi4--arrows) 0))
          (user-error "Unexpected camera actions in %s" file))
        (when (equal file base) (romacs-game-hoi4--check-camera text))))))

(defun romacs-game-hoi4--move (line file)
  "Move a simple Ctrl shortcut.  Refuse occupied fallbacks and chord prefixes."
  (cond
   ((string-match "\\`[ \t]*shortcut[ \t]*=[ \t]*\"ctrl\\+\\([a-z]\\)\"[ \t\r]*\\(?:#.*\\)?\\'" line)
    (replace-match (concat "shift+" (match-string 1 line)) t t line 1))
   ((and (not (string-match-p "\\bshortcut\\b" line))
         (string-match-p "\\`[ \t]*[a-z0-9_]+[ \t]*=" line))
    line)
   (t (user-error "Conflicting or unsupported shortcut in %s: %s" file line))))

(defun romacs-game-hoi4--interfaces (game chords)
  (let* ((dir (file-name-as-directory (expand-file-name "interface" game)))
         (files (directory-files-recursively dir "\\.[gG][uU][iI]\\'"))
         (pattern (concat "^[^#\n]*" chords "[^\n]*"))
         copies)
    (unless files (user-error "Missing HOI4 interface files"))
    (dolist (file files)
      (let ((text (romacs-game-hoi4--read file)))
        (when (string-match-p chords text)
          (let ((edited (replace-regexp-in-string
                         pattern (lambda (line) (romacs-game-hoi4--move line file)) text t t)))
            (unless (equal text edited)
              (push (cons (concat "romacs/interface/" (substring file (length dir))) edited)
                    copies))))))
    copies))

(defun romacs-game-hoi4--write (dir files)
  (make-directory dir)
  (let ((coding-system-for-write 'no-conversion) done)
    (unwind-protect
        (progn
          (dolist (file files)
            (let ((path (expand-file-name (car file) dir)))
              (make-directory (file-name-directory path) t)
              (write-region (cdr file) nil path nil 'silent nil 'excl)))
          (setq done t))
      (unless done (delete-directory dir t)))))

(defun romacs-game-hoi4-export (game-dir destination bindings)
  "Export a local HOI4 1.20 mod kit to a NEW directory and return DESTINATION.
GAME-DIR is the installed game root.  Pass (romacs-game-bindings 'hoi4)
as BINDINGS, one distinct C-letter key per arrow.  The kit contains
romacs.mod and romacs/ for the user's mod directory.  Enabling the mod
and selecting the profile are separate steps.  Keep the interface
copies private and regenerate after updates.  Other mods and user
overrides are unchecked."
  (let* ((case-fold-search t)
         (dir (directory-file-name (expand-file-name destination)))
         (chords (romacs-game-hoi4--chords bindings)))
    (when (or (file-exists-p dir) (file-symlink-p dir)
              (file-in-directory-p (file-name-directory dir) game-dir))
      (user-error "Choose a new directory outside the HOI4 installation"))
    (romacs-game-hoi4--check-version game-dir)
    (when (file-exists-p (expand-file-name "keybind_profiles/romacs.txt" game-dir))
      (user-error "HOI4 already has a Romacs profile"))
    (romacs-game-hoi4--check-keys game-dir chords)
    (romacs-game-hoi4--write
     dir (append (list (cons "romacs.mod" (concat romacs-game-hoi4--descriptor "path=\"mod/romacs\"\n"))
                       (cons "romacs/descriptor.mod" romacs-game-hoi4--descriptor)
                       (cons "romacs/keybind_profiles/romacs.txt" (romacs-game-hoi4--profile bindings)))
                 (romacs-game-hoi4--interfaces game-dir chords)))
    destination))

(provide 'romacs-game-hoi4)
;;; romacs-game-hoi4.el ends here
