;;; romacs-steam-reader.el --- Read Steam metadata in a Library worker  -*- lexical-binding: t; -*-

(require 'cl-lib)

(defun romacs-steam-reader--game (game)
  "Validate GAME before it becomes a Library item or a launch target."
  (let ((id (plist-get game :appid))
        (name (plist-get game :name))
        (played (plist-get game :last_played)))
    (unless (and (integerp id) (<= 1 id #xffffffff)
                 (stringp name) (not (string-empty-p name))
                 (memq (plist-get game :installed) '(t :false)) (natnump played))
      (error "Invalid Steam game record"))
    (list :id id :name (replace-regexp-in-string "[[:cntrl:]]+" " " name)
          :installed (eq (plist-get game :installed) t)
          :played (and (> played 0) (format-time-string "%Y-%m-%d" played))
          :cover (plist-get game :cover))))

(defun romacs-steam-reader--entry (game)
  "Library owns the tags and history.  Only the App ID belongs in the bookmark."
  (let ((id (plist-get game :id)))
    (list (format "steam:%d" id) (plist-get game :name)
          :tags (when (plist-get game :installed) '("installed"))
          :place `((handler . romacs-steam-bookmark-jump) (appid . ,id)))))

(defun romacs-steam-read (source &optional id)
  "Read SOURCE in a worker.  Return Library rows, or current details for ID."
  (let* ((default-directory (expand-file-name "~/"))
         (root (plist-get source :root))
         (program (plist-get source :host))
         (lines (apply #'process-lines program "library" (when root (list "--root" root))))
         (reply (json-parse-string (string-join lines "\n") :object-type 'plist :null-object nil))
         (games (plist-get reply :games))
         (warnings (plist-get reply :warnings)))
    (unless (and (vectorp games) (vectorp warnings))
      (error "Expected games and warnings from %s" program))
    (when (and (not id) (> (length warnings) 0))
      ;; A partial scan must never remove other games from the database.
      (if-let* ((report (plist-get source :failed-prefix)))
          (funcall report "steam:" (string-join warnings "\n"))
        (error "Incomplete Steam scan: %s" (aref warnings 0))))
    (if id
        (if-let* ((game (seq-find (lambda (item) (equal (plist-get item :appid) id)) games)))
            (romacs-steam-reader--game game)
          (error "Steam game %d is unavailable" id))
      (mapcar (lambda (item) (romacs-steam-reader--entry (romacs-steam-reader--game item))) games))))

(provide 'romacs-steam-reader)
;;; romacs-steam-reader.el ends here
