package flashsale

import "github.com/chinmay29hub/failcraft/cli/internal/stack"

func init() {
	register(KindTech{"cache_kv", "redis"}, (*renderer).redis)
	register(KindTech{"cache_kv", "memcached"}, (*renderer).memcached)
	register(KindTech{"nosql", "dynamodb"}, (*renderer).dynamodb)
}

// redis renders Valkey's topology with the Redis 8 image and redis-server.
func (r *renderer) redis(b Box) ([]stack.Service, error) {
	return r.respServer(b, "redis", "redis-server", "redis-cli")
}

// memcached renders one server with a fixed 64 MiB item memory. The image already runs as uid 11211.
func (r *renderer) memcached(b Box) ([]stack.Service, error) {
	s, err := r.base(b, b.ID, "cache_kv", "memcached")
	if err != nil {
		return nil, err
	}
	s.Command = []string{"memcached", "-m", "64", "-c", "1024"}
	s.Ports = []int{11211}
	s.Health = &stack.Health{Test: []string{"CMD", "bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/11211"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
	s.MemEstimateMiB, s.Hardened = 80, true
	return []stack.Service{s}, nil
}

// dynamodb renders DynamoDB Local in memory (opt-in image: not OSI licensed). It ignores provisioned throughput,
// so a design's per-item write limit stays a model-only effect.
func (r *renderer) dynamodb(b Box) ([]stack.Service, error) {
	s, err := r.base(b, b.ID, "nosql", "dynamodb-local")
	if err != nil {
		return nil, err
	}
	s.Command = []string{"-jar", "DynamoDBLocal.jar", "-inMemory", "-sharedDb", "-port", "8000"}
	s.Ports = []int{dynamoPort}
	s.Health = &stack.Health{Test: []string{"CMD", "bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8000"}, IntervalS: 2, TimeoutS: 3, Retries: 60}
	s.MemEstimateMiB, s.Hardened = 400, true
	return []stack.Service{s}, nil
}
