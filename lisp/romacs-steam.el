;;; romacs-steam.el --- Games in the Romacs Library  -*- lexical-binding: t; -*-

(require 'library-ui)
(require 'library-store)
(require 'image)
(require 'isolate)
(require 'romacs-ui-card)
(require 'romacs-key-hint)
(require 'romacs-ui)
(require 'keymap-popup)
(require 'romacs-mode-menu)

(defgroup romacs-steam nil
  "Steam games in the Romacs Library."
  :group 'library)

(defconst romacs-steam--directory
  (file-name-directory (or load-file-name buffer-file-name (locate-library "romacs-steam"))))

(defcustom romacs-steam-host-program "romacs-game-host"
  "Library reader.  For the default name prefer this checkout's release build."
  :type 'string)

(defcustom romacs-steam-root nil
  "Steam directory, or nil to discover it automatically."
  :type '(choice (const :tag "Automatic" nil) directory))

(defcustom romacs-steam-program "steam"
  "Steam executable for explicit game actions."
  :type 'string)

(defcustom romacs-steam-game-profiles
  '((394360 hoi4 "hoi4.exe" "-gdpr-compliant")
    (814380 sekiro "sekiro.exe"))
  "Installed Windows games offered for play in a Romacs buffer.
Entries are (APPID KEY-PROFILE EXECUTABLE ARG...).  KEY-PROFILE is
a symbol from `romacs-game-key-profiles' or nil for ordinary input.
EXECUTABLE is relative to the Steam installation of that game.
Arguments are literal strings.  Only register games you trust."
  :type '(repeat (list (integer :tag "Steam App ID")
                       (symbol :tag "Key profile")
                       (string :tag "Executable")
                       (repeat :inline t :tag "Arguments" string))))

;; A Library worker may have started before this extension was loaded.
(defconst romacs-steam--reader
  '(lambda (source &optional id)
     (require 'romacs-steam-reader (plist-get source :reader))
     (romacs-steam-read source id)))

(defun romacs-steam--source ()
  (let ((local (expand-file-name "../target/release/romacs-game-host" romacs-steam--directory)))
    (list :type 'game :scan romacs-steam--reader
          :reader (expand-file-name "romacs-steam-reader.el" romacs-steam--directory)
          :root (when romacs-steam-root (expand-file-name romacs-steam-root))
          :host (if (and (equal romacs-steam-host-program "romacs-game-host")
                         (file-executable-p local))
                    local romacs-steam-host-program))))

;;;###autoload
(defun romacs-steam-register ()
  "Register Steam with Library without starting a scan or the client."
  (interactive)
  (let ((existing (assoc-string "Steam" library-sources t)))
    (when (and existing (not (equal (plist-get (cdr existing) :scan) romacs-steam--reader)))
      (user-error "A different Library source already uses the name Steam"))
    (unless (assq 'game library-types)
      (add-to-list 'library-types '(game :label "Game" :plural "Games" :icon "🎮") t))
    (if existing (setcdr existing (romacs-steam--source))
      (add-to-list 'library-sources (cons "Steam" (romacs-steam--source)) t))))

(defun romacs-steam--refresh-after-scan ()
  (remove-hook 'library-refresh-hook #'romacs-steam--refresh-after-scan)
  (library-refresh))

;;;###autoload
(defun romacs-steam ()
  "Browse Steam in the Library.  RET inspects a game without launching it."
  (interactive)
  (let ((busy (library-refreshing-p)))
    (romacs-steam-register)
    (library-ui (if (or (assoc "Steam" (library-count-by 'source))
                         (assq 'game (library-count-by 'type)))
                     "type:game in:Steam" "type:game"))
    (cond (busy (add-hook 'library-refresh-hook #'romacs-steam--refresh-after-scan))
          ((not (library-refreshing-p)) (library-refresh)))
    (when (library-refreshing-p) (message "Checking Steam and other Library sources…"))))

(defun romacs-steam--launch (uri)
  "Give Steam its own lifetime, outside the Romacs server's user unit."
  (let* ((default-directory (expand-file-name "~/"))
         (program (or (executable-find romacs-steam-program)
                      (user-error "Cannot find %s" romacs-steam-program)))
         (runtime (getenv "XDG_RUNTIME_DIR")))
    (if (and runtime (file-exists-p (expand-file-name "systemd/private" runtime))
             (executable-find "systemd-run"))
        (let ((display (seq-filter #'getenv '("DISPLAY" "WAYLAND_DISPLAY" "XAUTHORITY"))))
          (unless (eql 0 (apply #'call-process "systemd-run" nil nil nil
                                "--user" "--quiet" "--collect" "--service-type=exec"
                                (append (mapcar (lambda (key) (concat "--setenv=" key)) display)
                                        (list "--" program uri))))
            (user-error "Could not start Steam via systemd-run")))
      (call-process program nil 0 nil uri))))

(defvar-local romacs-steam--id nil)
(defvar-local romacs-steam--game nil)
(defvar-local romacs-steam--request nil)

(defun romacs-steam--art (file)
  (when (and (stringp file) (file-name-absolute-p file) (not (file-remote-p file))
             (file-readable-p file))
    (ignore-errors
      (let* ((win (get-buffer-window (current-buffer) t))
             (width (- (window-body-width win t) (* 8 (window-font-width win))))
             (height (min 360 (max 80 (- (window-body-height win t) (* 11 (window-font-height win))))))
             (image (create-image file nil nil :scale 1 :max-width (min 520 (max 1 width))
                                  :max-height height)))
        (when image (propertize " " 'display image))))))

(declare-function romacs-game-start "romacs-game-session" (name profile args))

(defun romacs-steam--profile (game)
  "Return the launch profile of the installed GAME, if supported."
  (and (eq system-type 'gnu/linux) (plist-get game :installed)
       (assq (plist-get game :id) romacs-steam-game-profiles)))

(defun romacs-steam--start-buffer (game root)
  (pcase-let ((`(,id ,keys ,exe . ,args)
               (or (romacs-steam--profile game)
                   (user-error "No game buffer profile for this installation"))))
    (let ((load-path (cons romacs-steam--directory load-path)))
      (require 'romacs-game-session))
    (romacs-game-start
     (plist-get game :name) keys
     (append (when root (list "--root" root))
             (list "--appid" (number-to-string id) "--exe" exe)
             (when args (cons "--" (copy-sequence args)))))))

(defun romacs-steam--card (game)
  "Present GAME using the same card and key faces as Library."
  (let* ((installed (plist-get game :installed))
         (played (plist-get game :played))
         (head (romacs-ui-card-head (plist-get game :name) :look 'accent
                                    :state (if installed "Installed" "Cached")
                                    :state-tone (and installed 'success)))
         (meta (format "Steam  ·  App ID %d%s" (plist-get game :id)
                       (if played (concat "  ·  Last played " played) "")))
         (keys (append (when (romacs-steam--profile game)
                         '((romacs-steam-play-in-buffer . "Play in Romacs")))
                       (if installed '((romacs-steam-play . "Play via Steam"))
                         '((romacs-steam-open . "Show in Steam"))))))
    (romacs-ui-card
     (string-join (delq nil (list (propertize meta 'face 'romacs-ui-card-note)
                                  (romacs-steam--art (plist-get game :cover))
                                  (romacs-ui-rule :align-to '(- right 4))
                                  (romacs-key-hints (append keys '((romacs-steam-back . "Back to Library"))))))
                  "\n")
     :head head :look 'accent :quiet t :inset 2)))

(defun romacs-steam--draw (text)
  (let ((inhibit-read-only t))
    (erase-buffer)
    (insert "\n" text)
    (goto-char (point-min))))

(defun romacs-steam--done (job play root)
  "Show JOB's fresh metadata from ROOT and handle an explicit PLAY request."
  (setq romacs-steam--request nil)
  (condition-case err
      (let ((game (isolate-await job)))
        (romacs-steam--draw (romacs-steam--card game))
        (setq romacs-steam--game game))
    (error
     (setq romacs-steam--game nil)
     (romacs-steam--draw
      (romacs-ui-card (error-message-string err) :look 'warning :inset 2
                      :head "Game unavailable"
                      :footer (romacs-key-hint "\\[romacs-steam-refresh] Retry   \\[romacs-steam-back] Back")))))
  (when (and play romacs-steam--game (get-buffer-window (current-buffer) t))
    (if (not (plist-get romacs-steam--game :installed))
        (message "Game is no longer installed")
      (condition-case err
          (if (eq play 'buffer)
              (if (eq (window-buffer (selected-window)) (current-buffer))
                  (romacs-steam--start-buffer romacs-steam--game root)
                (message "Select the game card to play in Romacs"))
            (romacs-steam--launch (format "steam://rungameid/%d" romacs-steam--id))
            (message "Asked Steam to play %s" (plist-get romacs-steam--game :name)))
        (error (message "%s" (error-message-string err)))))))

(defun romacs-steam--check (play)
  (let* ((owner (current-buffer))
         (source (romacs-steam--source))
         (job (isolate-spawn romacs-steam--reader source romacs-steam--id
                             :directory (expand-file-name "~/"))))
    (setq romacs-steam--request job)
    (isolate-on-done
     job (lambda (done)
           (when (and (buffer-live-p owner)
                      (eq done (buffer-local-value 'romacs-steam--request owner)))
             (with-current-buffer owner (romacs-steam--done done play (plist-get source :root))))))))

(defun romacs-steam-refresh ()
  "Read the current installation and artwork again."
  (interactive nil romacs-steam-game-mode)
  (setq romacs-steam--game nil romacs-steam--request nil)
  (romacs-steam--draw (romacs-ui-card "Checking Steam…" :inset 2))
  (romacs-steam--check nil))

(defun romacs-steam-play ()
  "Play the selected game via Steam after verifying the installation."
  (interactive nil romacs-steam-game-mode)
  (when romacs-steam--request (user-error "Checking Steam"))
  (unless (plist-get romacs-steam--game :installed) (user-error "Game is not installed"))
  (message "Checking installation of %s…" (plist-get romacs-steam--game :name))
  (romacs-steam--check t))

(defun romacs-steam-play-in-buffer ()
  "Recheck the selected game and start it in a Romacs buffer."
  (interactive nil romacs-steam-game-mode)
  (when romacs-steam--request (user-error "Checking Steam"))
  (unless (romacs-steam--profile romacs-steam--game)
    (user-error "Play in Romacs requires an installed game with a Linux launch profile"))
  (message "Checking installation of %s…" (plist-get romacs-steam--game :name))
  (romacs-steam--check 'buffer))

(defun romacs-steam-open ()
  "Ask Steam to play this game or show its library page."
  (interactive nil romacs-steam-game-mode)
  (unless romacs-steam--game (user-error "No game selected"))
  (if (plist-get romacs-steam--game :installed)
      (romacs-steam-play)
    (romacs-steam--launch (format "steam://nav/games/details/%d" romacs-steam--id))
    (message "Asked Steam to show %s" (plist-get romacs-steam--game :name))))

(defun romacs-steam-back ()
  "Leave the game card and return to the previous view."
  (interactive nil romacs-steam-game-mode)
  (quit-window t))

(defvar-keymap romacs-steam-game-mode-map
  :parent special-mode-map
  "i" #'romacs-steam-play-in-buffer
  "p" #'romacs-steam-play
  "o" #'romacs-steam-open
  "g" #'romacs-steam-refresh
  "b" #'romacs-steam-back
  "q" #'romacs-steam-back
  "?" #'romacs-mode-menu)

(keymap-popup-annotate romacs-steam-game-mode-map
  :description "Steam"
  :exit-key "C-g"
  :group "Game"
  romacs-steam-play-in-buffer ("Play in Romacs" :if (lambda () (romacs-steam--profile romacs-steam--game)))
  romacs-steam-play ("Play via Steam" :if (lambda () (plist-get romacs-steam--game :installed)))
  romacs-steam-open ("Show in Steam" :if (lambda () (and romacs-steam--game (not (plist-get romacs-steam--game :installed)))))
  romacs-steam-refresh "Refresh"
  romacs-steam-back "Back to Library")

(romacs-mode-menu-register 'romacs-steam-game-mode 'romacs-steam-game-mode-map)

(define-derived-mode romacs-steam-game-mode special-mode "Steam Game"
  "A game selected in Library.  Only an explicit action contacts Steam."
  :interactive nil
  (setq-local header-line-format
              '((:eval (romacs-key-hints '((romacs-steam-refresh . "refresh")
                                            (romacs-mode-menu . "actions")))))))

;;;###autoload
(defun romacs-steam-bookmark-jump (record)
  "Select the game in Library bookmark RECORD without launching anything."
  (let ((id (alist-get 'appid (cdr record))))
    (unless (and (integerp id) (<= 1 id #xffffffff)
                 (equal (car record) (format "steam:%d" id)))
      (user-error "Steam App ID does not match the Library item"))
    (set-buffer (or (seq-find (lambda (buf)
                               (and (eq (buffer-local-value 'major-mode buf) 'romacs-steam-game-mode)
                                    (eql id (buffer-local-value 'romacs-steam--id buf))))
                             (buffer-list))
                    (generate-new-buffer "*Steam Game*")))
    (unless (eq major-mode 'romacs-steam-game-mode) (romacs-steam-game-mode))
    (setq romacs-steam--id id)
    (romacs-steam-refresh)))

(provide 'romacs-steam)
;;; romacs-steam.el ends here
