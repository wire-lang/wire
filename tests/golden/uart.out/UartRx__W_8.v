`timescale 1ns / 1ns
module UartRx__W_8 (
    input wire clk,
    input wire rst,
    input wire rxd,
    input wire [15:0] prescale,
    input wire dst_ready,
    output wire dst_valid,
    output wire [7:0] dst_data,
    output wire busy,
    output wire overrun_error,
    output wire frame_error
);
    reg [4:0] state;
    initial state = 5'd0;
    reg [18:0] timer;
    initial timer = 19'd0;
    reg line;
    initial line = 1'b1;
    reg receiving;
    initial receiving = 1'b0;
    reg [7:0] word;
    initial word = 8'd0;
    reg valid;
    initial valid = 1'b0;
    reg overrun;
    initial overrun = 1'b0;
    reg framing;
    initial framing = 1'b0;
    reg [7:0] shift;
    initial shift = 8'd0;
    wire _t22 = valid & dst_ready ? 1'b0 : valid;
    wire _t24 = timer != 19'd0;
    wire [1:0] _t27 = state[4:3];
    wire _t29 = _t27 == 2'd0;
    wire _t31 = ~line;
    wire [18:0] _t35 = {prescale, 3'd0};
    wire _t49 = _t27 == 2'd1;
    wire [4:0] _t52 = {2'd0, 3'd0};
    wire [18:0] _t56 = _t35 - 19'd1;
    wire [2:0] _t62 = state[2:0];
    wire _t65 = _t27 == 2'd2;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] _t67 = {line, shift};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [4:0] _t97 = _t65 ? (_t62 == 3'd7 ? {2'd3, 3'd0} : {2'd2, _t62 + 3'd1}) : _t52;
    wire [18:0] _t102 = _t49 ? (line ? timer : _t56) : _t65 ? _t56 : timer;
    wire [4:0] _t104 = _t49 ? (line ? _t52 : {2'd2, 3'd0}) : _t97;
    wire [18:0] _t109 = _t29 ? (_t31 ? (_t35 >> 1) - 19'd2 : timer) : _t102;
    wire [7:0] _t111 = _t29 ? (_t31 ? 8'd0 : shift) : _t49 ? shift : _t65 ? _t67[8:1] : shift;
    wire [4:0] _t112 = _t29 ? (_t31 ? {2'd1, 3'd0} : state) : _t104;
    wire [18:0] _t117 = _t24 ? timer - 19'd1 : _t109;
    wire [7:0] _t119 = _t24 ? shift : _t111;
    wire [4:0] _t120 = _t24 ? state : _t112;
    always @(posedge clk) begin
        if (rst) begin
            state <= 5'd0;
            timer <= 19'd0;
            line <= 1'b1;
            receiving <= 1'b0;
            word <= 8'd0;
            valid <= 1'b0;
            overrun <= 1'b0;
            framing <= 1'b0;
        end else begin
            state <= _t120;
            timer <= _t117;
            line <= rxd;
            receiving <= _t24 ? receiving : _t29 ? (_t31 ? 1'b1 : 1'b0) : receiving;
            word <= _t24 ? word : _t29 ? word : _t49 ? word : _t65 ? word : line ? shift : word;
            valid <= _t24 ? _t22 : _t29 ? _t22 : _t49 ? _t22 : _t65 ? _t22 : line ? 1'b1 : _t22;
            overrun <= _t24 ? 1'b0 : _t29 ? 1'b0 : _t49 ? 1'b0 : _t65 ? 1'b0 : line ? valid : 1'b0;
            framing <= _t24 ? 1'b0 : _t29 ? 1'b0 : _t49 ? 1'b0 : _t65 ? 1'b0 : line ? 1'b0 : 1'b1;
        end
    end
    always @(posedge clk) begin
        shift <= _t119;
    end
    assign dst_valid = valid;
    assign dst_data = word;
    assign busy = receiving;
    assign overrun_error = overrun;
    assign frame_error = framing;
endmodule
