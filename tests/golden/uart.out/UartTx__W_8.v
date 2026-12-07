`timescale 1ns / 1ns
module UartTx__W_8 (
    input wire clk,
    input wire rst,
    input wire src_valid,
    input wire [7:0] src_data,
    input wire [15:0] prescale,
    output wire src_ready,
    output wire txd,
    output wire busy
);
    localparam [1:0] TxState_Idle = 2'd0;
    localparam [1:0] TxState_Data = 2'd1;
    localparam [1:0] TxState_Stop = 2'd2;
    reg [4:0] state;
    initial state = 5'd0;
    reg [18:0] timer;
    initial timer = 19'd0;
    reg ready;
    initial ready = 1'b0;
    reg line;
    initial line = 1'b1;
    reg sending;
    initial sending = 1'b0;
    reg [7:0] shift;
    initial shift = 8'd0;
    wire _t14 = timer != 19'd0;
    wire [1:0] state_tag = state[4:3];
    wire state_is_Idle = state_tag == TxState_Idle;
    wire [18:0] _t27 = {prescale, 3'd0};
    wire [18:0] _t29 = _t27 - 19'd1;
    wire [2:0] _t39 = state[2:0];
    wire state_is_Data = state_tag == TxState_Data;
    wire [4:0] _t60 = _t39 == 3'd7 ? {TxState_Stop, 3'd0} : {TxState_Data, _t39 + 3'd1};
    wire [7:0] _t68 = state_is_Data ? shift >> 1 : shift;
    wire [4:0] _t70 = state_is_Data ? _t60 : {TxState_Idle, 3'd0};
    wire [18:0] _t72 = state_is_Idle ? (src_valid ? _t29 : timer) : state_is_Data ? _t29 : _t27;
    wire [7:0] _t74 = state_is_Idle ? (src_valid ? src_data : shift) : _t68;
    wire _t75 = state_is_Idle ? (src_valid ? 1'b0 : line) : state_is_Data ? shift[0] : 1'b1;
    wire [4:0] _t76 = state_is_Idle ? (src_valid ? {TxState_Data, 3'd0} : state) : _t70;
    wire [18:0] _t78 = _t14 ? timer - 19'd1 : _t72;
    wire [7:0] _t80 = _t14 ? shift : _t74;
    wire _t81 = _t14 ? line : _t75;
    wire [4:0] _t82 = _t14 ? state : _t76;
    always @(posedge clk) begin
        if (rst) begin
            state <= 5'd0;
            timer <= 19'd0;
            ready <= 1'b0;
            line <= 1'b1;
            sending <= 1'b0;
        end else begin
            state <= _t82;
            timer <= _t78;
            ready <= _t14 ? 1'b0 : state_is_Idle ? (src_valid ? ~ready : 1'b1) : ready;
            line <= _t81;
            sending <= _t14 ? sending : state_is_Idle ? (src_valid ? 1'b1 : 1'b0) : sending;
        end
    end
    always @(posedge clk) begin
        shift <= _t80;
    end
    assign src_ready = ready;
    assign txd = line;
    assign busy = sending;
endmodule
