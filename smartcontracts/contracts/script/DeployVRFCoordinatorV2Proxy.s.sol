// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "forge-std/Script.sol";
import "../src/VRFCoordinatorV2.sol";
import {ERC1967Proxy} from "@openzeppelin/contracts/proxy/ERC1967/ERC1967Proxy.sol";
import {DiceGame} from "../src/DiceGame.sol";
import "forge-std/console.sol";

contract DeployVRFCoordinatorV2Proxy is Script {
    function run() external returns (address proxyAddress, address implAddress) {
        // Get the deployer's private key for broadcasting the transaction
        uint256 deployerPrivateKey = vm.envUint("PRIVATE_KEY");
        require(deployerPrivateKey != 0, "PRIVATE_KEY must be set in .env");

        vm.startBroadcast(deployerPrivateKey);

        // Get Initial Owner Address from environment
        address initialOwner = vm.envAddress("INITIAL_OWNER_ADDRESS");
        require(initialOwner != address(0), "INITIAL_OWNER_ADDRESS must be set in .env");
        console.log("Initial Owner Address:", initialOwner);

        // Get Initial Backend Address from environment
        address initialBackend = vm.envAddress("INITIAL_BACKEND_ADDRESS");
        require(initialBackend != address(0), "INITIAL_BACKEND_ADDRESS must be set in .env");
        console.log("Initial Backend Address:", initialBackend);

        // Derive Initial Backend PubKey Hash from the backend address
        bytes32 initialBackendPubKeyHash = keccak256(abi.encodePacked(initialBackend));
        console.log("Derived Initial Backend PubKey Hash:", vm.toString(initialBackendPubKeyHash));

        // Set Initial Max Gas Per Fulfillment to a high default value
        uint256 initialMaxGasPerFulfillment = 5_000_000;
        console.log("Initial Max Gas Per Fulfillment (defaulted):", initialMaxGasPerFulfillment);

        // Deploy the implementation contract
        VRFCoordinatorV2 implementation = new VRFCoordinatorV2();
        implAddress = address(implementation);
        console.log("VRFCoordinatorV2 implementation deployed at:", implAddress);

        // Prepare the initialization call data
        bytes memory initData = abi.encodeWithSelector(
            VRFCoordinatorV2.initialize.selector,
            initialOwner,
            initialBackend,
            initialBackendPubKeyHash,
            initialMaxGasPerFulfillment
        );

        // Deploy the ERC1967Proxy
        ERC1967Proxy proxy = new ERC1967Proxy(implAddress, initData);
        proxyAddress = address(proxy);
        console.log("ERC1967Proxy for VRFCoordinatorV2 deployed at:", proxyAddress);

        // Deploy Dice Game

        DiceGame diceGame = new DiceGame(proxyAddress);
        address diceGameAddress = address(diceGame);
        console.log("Dice Game deployed at:", diceGameAddress);

        // Save deployed addresses to .env.deployed - REMOVED as Makefile handles this
        // string memory deployedEnvVars = string.concat(
        //     "PROXY_ADDRESS=", vm.toString(proxyAddress), "\n",
        //     "LOGIC_ADDRESS=", vm.toString(implAddress), "\n",
        //     "INITIAL_OWNER_ADDRESS=", vm.toString(initialOwner), "\n",
        //     "INITIAL_BACKEND_ADDRESS=", vm.toString(initialBackend), "\n",
        //     "DERIVED_INITIAL_BACKEND_PUBKEY_HASH=", vm.toString(initialBackendPubKeyHash), "\n", // Updated name
        //     "DEFAULT_INITIAL_MAX_GAS_PER_FULFILLMENT=", vm.toString(initialMaxGasPerFulfillment) // Updated name
        // );
        // vm.writeFile(".env.deployed", deployedEnvVars);
        // console.log("Deployed addresses saved to .env.deployed");

        vm.stopBroadcast();
    }
}
