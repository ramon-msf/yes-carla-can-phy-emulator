# Artefatos da arquitetura veicular de referência

## Conteúdo
- `vehicle-reference-model.drawio`: diagrama editável no diagrams.net.
- `vehicle-reference-model.json`: especificação neutra dos ativos, tipos e relacionamentos.

## Modelo definido
Dois domínios funcionais (Powertrain e Body), cinco ECUs, duas redes CAN e uma Central Gateway ECU.

## Importante: estado de compatibilidade
O JSON fornecido é uma **especificação intermediária da arquitetura**, não é declarado como arquivo MAL/VehicleLang pronto para importação no AutoTARA. O formato de importação precisa ser produzido/validado pelo conversor e pelo esquema exato da versão local do AutoTARA. Não renomear este JSON para `.mal` ou `langgraph.json`.

## Tipos VehicleLang a validar
- `ECU`
- `CANNetwork`
- `GatewayECU`

## Limites do modelo
A arquitetura é genérica, não representa um veículo comercial específico. Os relacionamentos são lógicos. Não são modelados meio físico CAN, arbitragem, temporização elétrica, error frames ou transições para bus-off.

A `Central Gateway ECU` do modelo veicular não deve ser confundida com `can-gw` do Linux, que encaminha quadros entre interfaces virtuais no laboratório YES CARLA CAN.
