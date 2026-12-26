;;; romacs-steam.el --- Browse the local Steam library  -*- lexical-binding: t; -*-

(require 'image)
(require 'romacs-key-hint)
(require 'romacs-list)

(defgroup romacs-steam nil
  "Browse games discovered on this machine."
  :group 'games)

(defcustom romacs-steam-root nil
  "Steam installation directory, or nil for automatic discovery."
  :type '(choice (const :tag "Automatic" nil) directory))

(defcustom romacs-steam-host-program
  (or (when load-file-name
        (let ((local (expand-file-name "../target/release/romacs-game-host"
                                       (file-name-directory load-file-name))))
          (and (file-executable-p local) local)))
      "romacs-game-host")
  "Host executable.  Prefer the release build beside this checkout."
  :type 'string)

(defcustom romacs-steam-program "steam"
  "Steam executable for explicit game actions."
  :type 'string)

(defvar-local romacs-steam--games nil)
(defvar-local romacs-steam--shown 0)
(defvar-local romacs-steam--filter "")
(defvar-local romacs-steam--request nil)
(defvar-local romacs-steam--error nil)
(defvar-local romacs-steam--warnings nil)
(defvar-local romacs-steam--game nil)
(defvar-local romacs-steam--details nil)

(defun romacs-steam--row (game)
  "Give GAME a stable list identity and a single-line title."
  (let ((id (plist-get game :appid))
        (name (plist-get game :name))
        (played (plist-get game :last_played)))
    (unless (and (integerp id) (> id 0) (stringp name) (natnump played)
                 (memq (plist-get game :installed) '(t :false)))
      (error "Invalid game in library response"))
    (list :kind 'game :id id :name (replace-regexp-in-string "[[:cntrl:]]+" " " name)
          :installed (eq (plist-get game :installed) t)
          :played (and (> played 0) (format-time-string "%Y-%m-%d" played))
          :cover (plist-get game :cover))))

(defun romacs-steam--status (game)
  (if (plist-get game :installed)
      (propertize "Installed" 'face 'success)
    (propertize "Cached" 'face 'shadow)))

(defun romacs-steam--line (game width)
  "Keep the title and status visible as WIDTH shrinks."
  (let* ((played (and (>= width 54) (plist-get game :played)))
         (tail (if (>= width 54) 20 0))
         (title-width (max 1 (- (min 92 width) tail 12)))
         (status (romacs-steam--status game)))
    (concat " " (romacs-list-cell (plist-get game :name) title-width)
            (propertize "  " 'display `(space :align-to ,(+ title-width 3)))
            (if played (romacs-list-cell status 9) status)
            (when played (propertize (concat "   Played " played) 'face 'shadow)))))

(defun romacs-steam--header ()
  (romacs-key-hints-after
   (concat (propertize " Steam " 'face 'bold)
           (cond (romacs-steam--request "Loading")
                 ((string-empty-p romacs-steam--filter) (number-to-string romacs-steam--shown))
                 (t (format "%d/%d" romacs-steam--shown (length romacs-steam--games))))
           "   ")
   (append (when romacs-steam--warnings '((romacs-steam-warnings . "warnings")))
           (when (and (> romacs-steam--shown 0) (not romacs-steam--request))
             '((romacs-steam-details . "details")))
           (when romacs-steam--games '((romacs-steam-filter . "filter")))
           '((romacs-steam-refresh . "refresh"))
           (when (> romacs-steam--shown 1)
             '((romacs-list-next . "next") (romacs-list-previous . "previous")))
           '((quit-window . "quit")))
   'shadow))

(defun romacs-steam--empty ()
  (cond (romacs-steam--request " Reading the Steam library…")
        (romacs-steam--error
         (concat (propertize " Library unavailable\n" 'face 'error)
                 " " romacs-steam--error "\n"
                 (romacs-key-hint " \\[romacs-steam-refresh] to retry after checking romacs-steam-host-program and romacs-steam-root.")))
        (romacs-steam--games
         (romacs-key-hint " No matches. Use \\[romacs-steam-filter] and clear the filter."))
        (t (romacs-key-hint " No games found. Check romacs-steam-root, then \\[romacs-steam-refresh] to refresh."))))

(defun romacs-steam--draw ()
  "Filter the host's installed-first order without re-ranking matches."
  (let ((rows romacs-steam--games)
        (filter (unless (string-empty-p romacs-steam--filter) romacs-steam--filter)))
    (when filter
      (setq rows (mapcar #'car
                         (romacs-match-rows
                          (mapcar (lambda (row) (list row (plist-get row :name) (plist-get row :id))) rows)
                          filter '(1 2)))))
    ;; Restoring a vanished row by line number can land past the final match.
    (when rows
      (let ((id (plist-get (romacs-list-row) :id)))
        (unless (seq-some (lambda (row) (eql id (plist-get row :id))) rows)
          (setq romacs-list-drawn-width nil))))
    (setq romacs-steam--shown (length rows)
          mode-line-process (romacs-list-filter-lighter filter)
          truncate-lines (and rows t))
    (romacs-list-render (current-buffer) rows)))

(defun romacs-steam-filter ()
  "Filter games by title or App ID as you type.  Clear to show all."
  (interactive nil romacs-steam-mode)
  (let ((buffer (current-buffer)))
    (romacs-list-read-filter
     romacs-steam--filter
     (lambda (text)
       (when (buffer-live-p buffer)
         (with-current-buffer buffer
           (when (derived-mode-p 'romacs-steam-mode)
             (setq romacs-steam--filter text)
             (romacs-steam--draw))))))))

(defun romacs-steam-warnings ()
  "Show diagnostics from the last library scan."
  (interactive nil romacs-steam-mode)
  (message "%s" (if romacs-steam--warnings (string-join romacs-steam--warnings "\n")
                  "No library warnings")))

(defun romacs-steam--fail (err)
  (setq romacs-steam--games nil romacs-steam--warnings nil
        romacs-steam--error (error-message-string err))
  (romacs-steam--draw))

(defun romacs-steam--cancel ()
  "Disown the scan before stopping it, even if its sentinel runs now."
  (let ((process romacs-steam--request))
    (setq romacs-steam--request nil)
    (when (and process (process-live-p process)) (delete-process process))))

(defun romacs-steam--invalidate ()
  "Withdraw the previous selection before a new scan or library teardown."
  (when (buffer-live-p romacs-steam--details)
    (with-current-buffer romacs-steam--details
      (when (derived-mode-p 'romacs-steam-detail-mode)
        (setq romacs-steam--game nil)
        (let ((inhibit-read-only t))
          (erase-buffer)
          (insert (romacs-key-hint " Library changed.  \\[quit-window] to select a game again."))))))
  (setq romacs-steam--details nil))

(defun romacs-steam--receive (process output)
  (setq romacs-steam--request nil)
  (condition-case err
      (let ((status (process-exit-status process)))
        (unless (zerop status) (error "Host exited %d. %s" status (string-trim output)))
        (let ((result (json-parse-string output :object-type 'plist :null-object nil)))
          (unless (and (vectorp (plist-get result :games)) (vectorp (plist-get result :warnings)))
            (error "Expected games and warnings from romacs-game-host"))
          (setq romacs-steam--games (mapcar #'romacs-steam--row (plist-get result :games))
                romacs-steam--warnings (append (plist-get result :warnings) nil)
                romacs-steam--error nil)
          (romacs-steam--draw)))
    (error (romacs-steam--fail err))))

(defun romacs-steam-refresh ()
  "Request a fresh library.  Only the latest process may replace the rows."
  (interactive nil romacs-steam-mode)
  (let ((owner (current-buffer)) (default-directory (expand-file-name "~/")) chunks)
    (romacs-steam--invalidate)
    (romacs-steam--cancel)
    (condition-case err
        (progn
          (setq romacs-steam--request
                (make-process
                 :name "steam-library" :noquery t :connection-type 'pipe :coding 'utf-8-unix
                 :command (append (list romacs-steam-host-program "library")
                                  (when romacs-steam-root (list "--root" (expand-file-name romacs-steam-root))))
                 :filter (lambda (_process chunk) (push chunk chunks))
                 :sentinel
                 (lambda (process _event)
                   (when (and (not (process-live-p process)) (buffer-live-p owner)
                              (eq process (buffer-local-value 'romacs-steam--request owner)))
                     (with-current-buffer owner
                       (romacs-steam--receive process (string-join (nreverse chunks))))))))
          (unless romacs-steam--games (romacs-steam--draw)))
      (error (romacs-steam--fail err)))))

(defvar-keymap romacs-steam-mode-map
  :parent romacs-list-mode-map
  "RET" #'romacs-steam-details
  "/" #'romacs-steam-filter
  "g" #'romacs-steam-refresh
  "w" #'romacs-steam-warnings)

(define-derived-mode romacs-steam-mode romacs-list-mode "Steam"
  "Browse installed games and local cache candidates."
  :interactive nil
  (setq-local romacs-list-line-function #'romacs-steam--line
              romacs-list-redraw-function #'romacs-steam--draw
              romacs-list-empty-function #'romacs-steam--empty
              revert-buffer-function (lambda (&rest _) (romacs-steam-refresh))
              header-line-format '((:eval (romacs-steam--header))))
  (add-hook 'quit-window-hook #'romacs-steam--quit nil t)
  (dolist (hook '(kill-buffer-hook change-major-mode-hook))
    (add-hook hook #'romacs-steam--cancel nil t)
    (add-hook hook #'romacs-steam--invalidate nil t)))

(defun romacs-steam--quit ()
  (when romacs-steam--request
    (romacs-steam--cancel)
    (unless romacs-steam--games
      (setq romacs-steam--error "Scan cancelled.")
      (romacs-steam--draw))))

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

(defun romacs-steam-open ()
  "Ask Steam to run the installed game or show the cached game's page."
  (interactive nil romacs-steam-detail-mode)
  (unless romacs-steam--game (user-error "Select a game first"))
  (let ((uri (format (if (plist-get romacs-steam--game :installed)
                         "steam://rungameid/%d" "steam://nav/games/details/%d")
                     (plist-get romacs-steam--game :id))))
    (romacs-steam--launch uri)
    (message "Asked Steam to %s %s"
             (if (plist-get romacs-steam--game :installed) "play" "show")
             (plist-get romacs-steam--game :name))))

(defvar-keymap romacs-steam-detail-mode-map
  :parent special-mode-map
  "b" #'quit-window
  "o" #'romacs-steam-open)

(define-derived-mode romacs-steam-detail-mode special-mode "Steam Game"
  "Inspect a game.  Opening it in Steam requires an explicit action."
  :interactive nil)

(defun romacs-steam--cover (file)
  (when (and (stringp file) (file-name-absolute-p file) (not (file-remote-p file)) (file-readable-p file))
    (ignore-errors
      (let ((width (- (window-body-width nil t) (* 3 (window-font-width)))))
        (create-image file nil nil :scale 1 :max-width (min 460 (max 1 width)) :max-height 300)))))

(defun romacs-steam--visit (name mode)
  "Reuse the buffer in MODE, leaving unrelated buffers named NAME alone."
  (pop-to-buffer-same-window
   (or (seq-find (lambda (buffer) (eq mode (buffer-local-value 'major-mode buffer))) (buffer-list))
       (generate-new-buffer name)))
  (unless (eq major-mode mode) (funcall mode)))

(defun romacs-steam-details ()
  "Show the game at point without starting Steam."
  (interactive nil romacs-steam-mode)
  (when romacs-steam--request (user-error "Library refresh in progress"))
  (let ((game (or (romacs-list-row) (user-error "Select a game first")))
        (library (current-buffer)))
    (romacs-steam--visit "*Steam Game*" #'romacs-steam-detail-mode)
    (let ((details (current-buffer)))
      (with-current-buffer library (setq romacs-steam--details details)))
    (setq romacs-steam--game game)
    (let ((inhibit-read-only t))
      (erase-buffer)
      (insert "\n  " (propertize (plist-get game :name) 'face 'bold) "\n\n")
      (when-let* ((cover (romacs-steam--cover (plist-get game :cover))))
        (insert "  ") (insert-image cover " ") (insert "\n\n"))
      (insert "  " (romacs-steam--status game)
              (propertize (format "   App ID %d" (plist-get game :id)) 'face 'shadow) "\n")
      (when-let* ((played (plist-get game :played)))
        (insert "  Last played " played "\n"))
      (insert "\n  " (romacs-key-hints
                      `((romacs-steam-open . ,(if (plist-get game :installed) "Play via Steam" "Show in Steam"))
                        (quit-window . "Back to library"))))
      (goto-char (point-min)))))

;;;###autoload
(defun romacs-steam ()
  "Browse games from the local Steam installation."
  (interactive)
  (romacs-steam--visit "*Steam*" #'romacs-steam-mode)
  (romacs-steam-refresh))

(provide 'romacs-steam)
;;; romacs-steam.el ends here
