// Command failcraft runs Failcraft simulations against real infrastructure.
package main

import (
	"os"
)

func main() {
	os.Exit(run(os.Args[1:], newApp()))
}
