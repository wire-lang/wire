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
    wire [1:0] _t18 = state[4:3];
    wire _t20 = _t18 == 2'd0;
    wire [18:0] _t27 = {prescale, 3'd0};
    wire [18:0] _t29 = _t27 - 19'd1;
    wire [2:0] _t39 = state[2:0];
    wire _t42 = _t18 == 2'd1;
    wire [4:0] _t70 = _t42 ? (_t39 == 3'd7 ? {2'd2, 3'd0} : {2'd1, _t39 + 3'd1}) : {2'd0, 3'd0};
    wire [4:0] _t76 = _t20 ? (src_valid ? {2'd1, 3'd0} : state) : _t70;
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
            timer <= _t14 ? timer - 19'd1 : _t20 ? (src_valid ? _t29 : timer) : _t42 ? _t29 : _t27;
            ready <= _t14 ? 1'b0 : _t20 ? (src_valid ? ~ready : 1'b1) : ready;
            line <= _t14 ? line : _t20 ? (src_valid ? 1'b0 : line) : _t42 ? shift[0] : 1'b1;
            sending <= _t14 ? sending : _t20 ? (src_valid ? 1'b1 : 1'b0) : sending;
        end
    end
    always @(posedge clk) begin
        shift <= _t14 ? shift : _t20 ? (src_valid ? src_data : shift) : _t42 ? shift >> 1 : shift;
    end
    assign src_ready = ready;
    assign txd = line;
    assign busy = sending;
endmodule
