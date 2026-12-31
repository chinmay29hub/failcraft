package render

import (
	"math"
	"strconv"

	corev1 "k8s.io/api/core/v1"
	"k8s.io/apimachinery/pkg/api/resource"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

const (
	cnpgAPI     = "postgresql.cnpg.io/v1"
	cnpgInitKey = "init.sql"
)

// cnpg renders s as a CloudNativePG Cluster (database and owner failcraft) plus the Secret holding its post-init SQL. The operator owns the
// pods and the Services <name>-rw, -ro and -r.
func cnpg(ns string, labels map[string]string, s stack.Service) []Manifest {
	secretName := s.Name + "-init"
	sec := &corev1.Secret{TypeMeta: metav1.TypeMeta{APIVersion: "v1", Kind: "Secret"},
		ObjectMeta: metav1.ObjectMeta{Name: secretName, Namespace: ns, Labels: labels}, StringData: map[string]string{cnpgInitKey: s.CNPG.InitSQL}}
	owner := &corev1.Secret{TypeMeta: metav1.TypeMeta{APIVersion: "v1", Kind: "Secret"}, Type: corev1.SecretTypeBasicAuth,
		ObjectMeta: metav1.ObjectMeta{Name: s.Name + "-owner", Namespace: ns, Labels: labels},
		StringData: map[string]string{"username": "failcraft", "password": s.CNPG.OwnerPassword}}
	spec := map[string]any{
		"instances": int64(s.CNPG.Instances),
		"imageName": s.Image,
		"postgresql": map[string]any{"parameters": map[string]any{
			"max_connections": strconv.Itoa(s.CNPG.MaxConnections), "superuser_reserved_connections": "3",
		}},
		"storage":           map[string]any{"size": "1Gi"},
		"inheritedMetadata": map[string]any{"labels": toAnyMap(labels)}, // the pods carry app.kubernetes.io/name like any workload
		// CNPG runs post-init SQL in one transaction, so it cannot CREATE DATABASE: the operator creates the database
		// and its owner (with the password of the owner secret), and the SQL (ALTER ROLE ...) runs in that database.
		"bootstrap": map[string]any{"initdb": map[string]any{"database": "failcraft", "owner": "failcraft",
			"secret": map[string]any{"name": owner.Name},
			"postInitApplicationSQLRefs": map[string]any{
				"secretRefs": []any{map[string]any{"name": secretName, "key": cnpgInitKey}},
			}}},
	}
	if s.CPUs > 0 {
		limit := int64(math.Round(s.CPUs * 1000))
		spec["resources"] = map[string]any{
			"limits":   map[string]any{"cpu": resource.NewMilliQuantity(limit, resource.DecimalSI).String()},
			"requests": map[string]any{"cpu": resource.NewMilliQuantity(CapRequestMilli(limit), resource.DecimalSI).String()},
		}
	}
	c := gatewayManifest(cnpgAPI, "Cluster", ns, s.Name, spec)
	c.Obj.(map[string]any)["metadata"].(map[string]any)["labels"] = toAnyMap(labels)
	return []Manifest{{APIVersion: "v1", Kind: "Secret", Name: secretName, Obj: sec},
		{APIVersion: "v1", Kind: "Secret", Name: owner.Name, Obj: owner}, c}
}
