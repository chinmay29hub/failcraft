package loadgen

import (
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"strconv"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

// reply is the checkout or admission service response body.
type reply struct {
	Outcome     string  `json:"outcome"`
	OrderID     uint64  `json:"order_id"`
	Code        string  `json:"code"`
	PollAfterMS uint32  `json:"poll_after_ms"`
	RetryAtMS   *uint32 `json:"retry_at_ms"`
	// retryAfterNs is a 429's Retry-After header (whole seconds), not part of the body.
	retryAfterNs uint64
}

// Classify turns one checkout response, or the transport error that replaced it, into a ledger
// outcome and code. A 409's body code is kept (unique_violation, ruling P6a-8).
func Classify(status int, body []byte, err error) (outcome, code string) {
	var r reply
	if json.Unmarshal(body, &r) != nil {
		r = reply{}
	}
	return classify(status, r, err)
}

func classify(status int, r reply, err error) (outcome, code string) {
	if err != nil {
		var ne net.Error
		if errors.As(err, &ne) && ne.Timeout() {
			return engine.OutcomeTimeout, "client_timeout"
		}
		return engine.OutcomeError, "connection"
	}
	switch {
	case status == http.StatusOK && r.Outcome == engine.OutcomeOK:
		return engine.OutcomeOK, ""
	case status == http.StatusAccepted && r.Outcome == engine.OutcomePending:
		return engine.OutcomePending, ""
	case status == http.StatusAccepted && r.Outcome == engine.OutcomeQueued && r.PollAfterMS > 0:
		return engine.OutcomeQueued, ""
	case status == http.StatusAccepted && r.Outcome == engine.OutcomeEntered && r.RetryAtMS != nil:
		return engine.OutcomeEntered, ""
	case status == http.StatusOK && r.Outcome == "not_selected":
		return engine.OutcomeNotDrawn, ""
	// any 403 is a deny: ModSecurity answers with nginx's HTML page, and the model never retries a block
	case status == http.StatusForbidden:
		return engine.OutcomeBlocked, ""
	case status == http.StatusConflict && (r.Outcome == engine.OutcomeSoldOut || r.Outcome == engine.OutcomeLimitExceeded):
		return r.Outcome, r.Code
	case status == http.StatusPaymentRequired:
		return engine.OutcomePaymentFailed, ""
	case status >= 500 && status <= 599:
		if r.Code != "" {
			return engine.OutcomeError, r.Code
		}
		return engine.OutcomeError, "http_" + strconv.Itoa(status)
	}
	return engine.OutcomeError, "unexpected_" + strconv.Itoa(status)
}
