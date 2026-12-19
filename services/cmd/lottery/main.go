package main

import (
	"github.com/chinmay29hub/failcraft/services/internal/gate"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func main() { svc.Main("lottery", gate.Build("lottery")) }
