;;; romacs-game-hoi4-tests.el --- Private HOI4 exporter fixtures  -*- lexical-binding: t; -*-

(require 'ert)
(require 'romacs-game)
(require 'romacs-game-hoi4)

(defconst romacs-game-hoi4-tests--bindings
  '(("C-f" . right) ("C-b" . left) ("C-n" . down) ("C-p" . up)))

(defun romacs-game-hoi4-tests--write (name text)
  (make-directory (file-name-directory (expand-file-name name)) t)
  (with-temp-file name (insert text)))

(defun romacs-game-hoi4-tests--read (name)
  (with-temp-buffer
    (insert-file-contents-literally name)
    (buffer-string)))

(defun romacs-game-hoi4-tests--fixture ()
  (romacs-game-hoi4-tests--write
   "game/launcher-settings.json" "{\"gameId\":\"hoi4\",\"rawVersion\":\"1.20.2.1\"}")
  (romacs-game-hoi4-tests--write
   "game/keybinds/00_keybinds.txt"
   (concat "# ctrl+f\nunused = { primary=\"ctrl+w\" }\n"
           (mapconcat (lambda (direction)
                        (format "camera_pan_%s = {\n primary = \"%s\"\n}\n"
                                direction (upcase direction)))
                      '("up" "down" "left" "right") "")))
  (romacs-game-hoi4-tests--write
   "game/interface/panel.gui"
   "# shortcut = \"ctrl+f\"\n\tshortcut = \"ctrl+f\" # keep\nshortcut=\"ctrl+n\"\nshortcut=\"ctrl+b\"\n")
  (romacs-game-hoi4-tests--write
   "game/interface/sub/menu.gui" "shortcut=\"b\"\nshortcut=\"ctrl+b\"\n")
  (romacs-game-hoi4-tests--write
   "game/interface/else.gui" "shortcut=\"ctrl+F1\"\ntext=\"ctrl+f\"\nshortcut=\"ctrl+h\"\n"))

(defmacro romacs-game-hoi4-tests--with-game (&rest body)
  (declare (indent 0))
  `(let ((default-directory (file-name-as-directory (make-temp-file "hoi4 test " t))))
     (unwind-protect
         (progn (romacs-game-hoi4-tests--fixture) ,@body)
       (delete-directory default-directory t))))

(defun romacs-game-hoi4-tests--export ()
  (romacs-game-hoi4-export "game" "kit" romacs-game-hoi4-tests--bindings))

(ert-deftest romacs-game-hoi4-export-command ()
  (romacs-game-hoi4-tests--with-game
    (let ((isolate-boot (if (eq isolate-boot 'bare) 'source isolate-boot))
          (romacs-game-key-profiles (copy-tree romacs-game-key-profiles)))
      (romacs-game-set-keys 'hoi4 '(("C-h" . left) ("C-j" . down) ("C-k" . up) ("C-l" . right)))
      (should (equal (isolate-await (romacs-game-export-hoi4 "game" "kit") 60)
                     (expand-file-name "kit")))
      (should (string-search "camera_pan_left={ primary=\"ctrl+h\" secondary=\"LEFT\" }"
                             (romacs-game-hoi4-tests--read "kit/romacs/keybind_profiles/romacs.txt"))))))

(ert-deftest romacs-game-hoi4-private-kit ()
  (romacs-game-hoi4-tests--with-game
    (let ((source (romacs-game-hoi4-tests--read "game/interface/panel.gui")))
      (should (equal "kit" (romacs-game-hoi4-tests--export)))
      (should (equal source (romacs-game-hoi4-tests--read "game/interface/panel.gui"))))
    (should (equal (romacs-game-hoi4-tests--read "kit/romacs.mod")
                   (concat (romacs-game-hoi4-tests--read "kit/romacs/descriptor.mod")
                           "path=\"mod/romacs\"\n")))
    (should (equal (romacs-game-hoi4-tests--read "kit/romacs/keybind_profiles/romacs.txt")
                   (concat "camera_pan_right={ primary=\"ctrl+f\" secondary=\"RIGHT\" }\n"
                           "camera_pan_left={ primary=\"ctrl+b\" secondary=\"LEFT\" }\n"
                           "camera_pan_down={ primary=\"ctrl+n\" secondary=\"DOWN\" }\n"
                           "camera_pan_up={ primary=\"ctrl+p\" secondary=\"UP\" }\n")))
    (should (equal (romacs-game-hoi4-tests--read "kit/romacs/interface/panel.gui")
                   (concat "# shortcut = \"ctrl+f\"\n\tshortcut = \"ctrl+shift+f\" # keep\n"
                           "shortcut=\"ctrl+shift+n\"\nshortcut=\"ctrl+shift+b\"\n")))
    (should (equal (romacs-game-hoi4-tests--read "kit/romacs/interface/sub/menu.gui")
                   "shortcut=\"b\"\nshortcut=\"ctrl+shift+b\"\n"))
    (should-not (file-exists-p "kit/romacs/interface/else.gui"))))

(ert-deftest romacs-game-hoi4-custom-letters ()
  (romacs-game-hoi4-tests--with-game
    (romacs-game-hoi4-export "game" "kit"
                             '(("C-h" . left) ("C-j" . down) ("C-k" . up) ("C-l" . right)))
    (should-not (file-exists-p "kit/romacs/interface/panel.gui"))
    (should (equal (romacs-game-hoi4-tests--read "kit/romacs/interface/else.gui")
                   "shortcut=\"ctrl+F1\"\ntext=\"ctrl+f\"\nshortcut=\"ctrl+shift+h\"\n"))
    (should (string-search "camera_pan_up={ primary=\"ctrl+k\" secondary=\"UP\" }"
                           (romacs-game-hoi4-tests--read "kit/romacs/keybind_profiles/romacs.txt")))))

(ert-deftest romacs-game-hoi4-preserves-line-endings-and-bytes ()
  (romacs-game-hoi4-tests--with-game
    (let ((coding-system-for-write 'no-conversion)
          (header (unibyte-string 35 32 233 13 10)))
      (write-region (concat header "shortcut=\"ctrl+p\"\r\n") nil
                    "game/interface/extra.gui" nil 'silent)
      (romacs-game-hoi4-tests--export)
      (with-temp-buffer
        (set-buffer-multibyte nil)
        (insert-file-contents-literally "kit/romacs/interface/extra.gui")
        (should (equal (buffer-string) (concat header "shortcut=\"ctrl+shift+p\"\r\n")))))))

(ert-deftest romacs-game-hoi4-rejects-unsupported-input ()
  (romacs-game-hoi4-tests--with-game
    (let ((rest (cdr romacs-game-hoi4-tests--bindings)))
      (dolist (item '(("C-b" . right) ("C-f" . down) ("C-F" . right)
                      ("C-1" . right) ("M-f" . right) ("C-f" . home)
                      ("C-f C-p" . right) ("C-w" . right) nil))
        (should-error (romacs-game-hoi4-export "game" "kit" (cons item rest)) :type 'user-error))
      (should-error (romacs-game-hoi4-export "game" "kit" rest) :type 'user-error))
    (should-not (file-exists-p "kit"))))

(ert-deftest romacs-game-hoi4-refuses-shortcut-collisions ()
  (romacs-game-hoi4-tests--with-game
    (dolist (line '("shortcut=\"ctrl+shift+b\"" "shortcut=\"SHIFT+CTRL+N\""
                    "shortcut=\"ctrl+f+g\"" "shortcut=ctrl+p" "shortcut=\n\"ctrl+f\""
                    "button = { shortcut=\"ctrl+f\" }"))
      (romacs-game-hoi4-tests--write "game/interface/sub/conflict.gui" line)
      (should-error (romacs-game-hoi4-tests--export) :type 'user-error)
      (should-not (file-exists-p "kit")))))

(ert-deftest romacs-game-hoi4-checks-keybind-files-and-camera-layout ()
  (romacs-game-hoi4-tests--with-game
    (dolist (extra '("other={ secondary=\"ctrl+p\" }" "other={ primary=\"ctrl+shift+n\" }"
                     "camera_pan_left={ primary=\"LEFT\" }"))
      (romacs-game-hoi4-tests--write "game/keybinds/extra.txt" extra)
      (should-error (romacs-game-hoi4-tests--export) :type 'user-error))
    (delete-file "game/keybinds/extra.txt")
    (let ((base "game/keybinds/00_keybinds.txt"))
      (romacs-game-hoi4-tests--write
       base (string-replace "DOWN" "LEFT" (romacs-game-hoi4-tests--read base))))
    (should-error (romacs-game-hoi4-tests--export) :type 'user-error)
    (should-not (file-exists-p "kit"))))

(ert-deftest romacs-game-hoi4-refuses-other-versions-or-profile-shadowing ()
  (romacs-game-hoi4-tests--with-game
    (romacs-game-hoi4-tests--write "game/keybind_profiles/romacs.txt" "existing")
    (should-error (romacs-game-hoi4-tests--export) :type 'user-error)
    (delete-file "game/keybind_profiles/romacs.txt")
    (romacs-game-hoi4-tests--write
     "game/launcher-settings.json" "{\"gameId\":\"hoi4\",\"rawVersion\":\"1.201\"}")
    (should-error (romacs-game-hoi4-tests--export) :type 'user-error)
    (should-not (file-exists-p "kit"))))

(ert-deftest romacs-game-hoi4-protects-existing-and-game-directories ()
  (romacs-game-hoi4-tests--with-game
    (make-symbolic-link "game" "alias")
    (make-symbolic-link "missing" "dangling")
    (romacs-game-hoi4-tests--write "kit/romacs.mod" "existing")
    (dolist (path '("game/sub" "alias/sub" "dangling" "kit/"))
      (should-error (romacs-game-hoi4-export "game" path romacs-game-hoi4-tests--bindings)
                    :type 'user-error))
    (should (equal "existing" (romacs-game-hoi4-tests--read "kit/romacs.mod")))
    (should-not (file-exists-p "game/sub"))))

(provide 'romacs-game-hoi4-tests)
;;; romacs-game-hoi4-tests.el ends here
