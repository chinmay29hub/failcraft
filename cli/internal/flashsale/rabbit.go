package flashsale

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

var ErrQueueNotFound = errors.New("RabbitMQ queue not found")

// RabbitAdmin reads the stack's RabbitMQ management endpoint.
type RabbitAdmin struct {
	BaseURL  string
	User     string
	Password string
}

var rabbitHTTP = &http.Client{
	Timeout: 2 * time.Second,
	CheckRedirect: func(*http.Request, []*http.Request) error {
		return http.ErrUseLastResponse
	},
}

func (r *RabbitAdmin) Queue(ctx context.Context, name string) (ready, unacked int, err error) {
	endpoint, err := url.Parse(r.BaseURL)
	if err != nil || endpoint.Host == "" || (endpoint.Scheme != "http" && endpoint.Scheme != "https") ||
		endpoint.User != nil || endpoint.RawQuery != "" || endpoint.Fragment != "" || name == "" {
		return 0, 0, errors.New("invalid RabbitMQ queue or management endpoint")
	}
	escapedBase := strings.TrimRight(endpoint.EscapedPath(), "/")
	endpoint.Path = strings.TrimRight(endpoint.Path, "/") + "/api/queues///" + name
	endpoint.RawPath = escapedBase + "/api/queues/%2F/" + url.PathEscape(name)
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint.String(), nil)
	if err != nil {
		return 0, 0, err
	}
	req.SetBasicAuth(r.User, r.Password)
	resp, err := rabbitHTTP.Do(req)
	if err != nil {
		return 0, 0, err
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode == http.StatusNotFound {
		return 0, 0, ErrQueueNotFound
	}
	if resp.StatusCode != http.StatusOK {
		return 0, 0, fmt.Errorf("RabbitMQ management returned HTTP %d", resp.StatusCode)
	}
	var state struct {
		Ready   int `json:"messages_ready"`
		Unacked int `json:"messages_unacknowledged"`
	}
	if err := json.NewDecoder(io.LimitReader(resp.Body, 1<<20)).Decode(&state); err != nil {
		return 0, 0, err
	}
	return state.Ready, state.Unacked, nil
}
