package server

import (
	"crypto/rand"
	"crypto/subtle"
	"encoding/base64"
	"net/http"
	"slices"
	"strconv"
	"strings"
)

const noSession = "Open the URL printed by `failcraft up` or `failcraft ui`."

// NewSecret returns 32 random bytes, base64url-encoded without padding.
func NewSecret() (string, error) {
	b := make([]byte, 32)
	if _, err := rand.Read(b); err != nil {
		return "", err
	}
	return base64.RawURLEncoding.EncodeToString(b), nil
}

// CookieName names the session cookie after the port: browsers do not scope cookies by port, so two
// sessions on one machine would otherwise overwrite each other.
func CookieName(port int) string { return "failcraft_session_" + strconv.Itoa(port) }

func equal(a, b string) bool { return subtle.ConstantTimeCompare([]byte(a), []byte(b)) == 1 }

func safeMethod(m string) bool {
	return m == http.MethodGet || m == http.MethodHead || m == http.MethodOptions
}

func securityHeaders(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		h := w.Header()
		h.Set("X-Content-Type-Options", "nosniff")
		h.Set("Referrer-Policy", "no-referrer") // the token URL never leaks through Referer
		h.Set("X-Frame-Options", "DENY")
		h.Set("Content-Security-Policy", "frame-ancestors 'none'")
		if strings.HasPrefix(r.URL.Path, "/api/") {
			h.Set("Cache-Control", "no-store")
		}
		next.ServeHTTP(w, r)
	})
}

// hostCheck refuses any Host but the loopback names of our port, which defeats DNS rebinding.
func hostCheck(port int, next http.Handler) http.Handler {
	allowed := []string{"127.0.0.1:" + strconv.Itoa(port), "localhost:" + strconv.Itoa(port)}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !slices.Contains(allowed, r.Host) {
			http.Error(w, "forbidden host", http.StatusForbidden)
			return
		}
		next.ServeHTTP(w, r)
	})
}

// auth trades the URL's token for a cookie once, then requires the cookie.
func auth(token, cookie string, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if q := r.URL.Query(); r.Method == http.MethodGet && q.Has("token") {
			if !equal(q.Get("token"), token) {
				http.Error(w, noSession, http.StatusUnauthorized)
				return
			}
			// No Secure: the UI is plain http on loopback, where Safari drops Secure cookies.
			http.SetCookie(w, &http.Cookie{Name: cookie, Value: token, Path: "/", HttpOnly: true, SameSite: http.SameSiteStrictMode}) //nolint:gosec // see above
			// One leading slash only: "//host/" or "/\host/" would redirect off-site.
			http.Redirect(w, r, "/"+strings.TrimLeft(r.URL.EscapedPath(), "/\\"), http.StatusSeeOther) //nolint:gosec // same-origin path, see above
			return
		}
		if c, err := r.Cookie(cookie); err != nil || !equal(c.Value, token) {
			http.Error(w, noSession, http.StatusUnauthorized)
			return
		}
		next.ServeHTTP(w, r)
	})
}

// csrfHeader requires the session's CSRF secret on every state-changing call.
func csrfHeader(secret string, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !safeMethod(r.Method) && !equal(r.Header.Get("X-Failcraft-CSRF"), secret) {
			http.Error(w, "missing or wrong X-Failcraft-CSRF header", http.StatusForbidden)
			return
		}
		next.ServeHTTP(w, r)
	})
}
