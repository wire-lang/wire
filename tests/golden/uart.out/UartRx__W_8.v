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
    localparam [1:0] RxState_Idle = 2'd0;
    localparam [1:0] RxState_Start = 2'd1;
    localparam [1:0] RxState_Data = 2'd2;
    localparam [1:0] RxState_Stop = 2'd3;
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
    wire [1:0] state_tag = state[4:3];
    wire _t31 = ~line;
    wire [18:0] _t35 = {prescale, 3'd0};
    wire [4:0] _t52 = {RxState_Idle, 3'd0};
    wire [18:0] _t56 = _t35 - 19'd1;
    wire [2:0] _t62 = state[2:0];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] _t67 = {line, shift};
    /* verilator lint_on UNUSEDSIGNAL */
    reg _t106;
    always @* begin
        case (state_tag)
            RxState_Idle, RxState_Start, RxState_Data: _t106 = 1'b0;
            default: _t106 = line ? valid : 1'b0;
        endcase
    end
    reg _t107;
    always @* begin
        case (state_tag)
            RxState_Idle, RxState_Start, RxState_Data: _t107 = 1'b0;
            default: _t107 = line ? 1'b0 : 1'b1;
        endcase
    end
    reg _t108;
    always @* begin
        case (state_tag)
            RxState_Idle, RxState_Start, RxState_Data: _t108 = _t22;
            default: _t108 = line ? 1'b1 : _t22;
        endcase
    end
    reg [18:0] _t109;
    always @* begin
        case (state_tag)
            RxState_Idle: _t109 = _t31 ? (_t35 >> 1) - 19'd2 : timer;
            RxState_Start: _t109 = line ? timer : _t56;
            RxState_Data: _t109 = _t56;
            default: _t109 = timer;
        endcase
    end
    reg [7:0] _t111;
    always @* begin
        case (state_tag)
            RxState_Idle: _t111 = _t31 ? 8'd0 : shift;
            RxState_Data: _t111 = _t67[8:1];
            default: _t111 = shift;
        endcase
    end
    reg [4:0] _t112;
    always @* begin
        case (state_tag)
            RxState_Idle: _t112 = _t31 ? {RxState_Start, 3'd0} : state;
            RxState_Start: _t112 = line ? _t52 : {RxState_Data, 3'd0};
            RxState_Data: _t112 = _t62 == 3'd7 ? {RxState_Stop, 3'd0} : {RxState_Data, _t62 + 3'd1};
            default: _t112 = _t52;
        endcase
    end
    reg [7:0] _t113;
    always @* begin
        case (state_tag)
            RxState_Idle, RxState_Start, RxState_Data: _t113 = word;
            default: _t113 = line ? shift : word;
        endcase
    end
    wire _t118 = _t24 ? receiving : state_tag == RxState_Idle ? (_t31 ? 1'b1 : 1'b0) : receiving;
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
            state <= _t24 ? state : _t112;
            timer <= _t24 ? timer - 19'd1 : _t109;
            line <= rxd;
            receiving <= _t118;
            word <= _t24 ? word : _t113;
            valid <= _t24 ? _t22 : _t108;
            overrun <= _t24 ? 1'b0 : _t106;
            framing <= _t24 ? 1'b0 : _t107;
        end
    end
    always @(posedge clk) begin
        shift <= _t24 ? shift : _t111;
    end
    assign dst_valid = valid;
    assign dst_data = word;
    assign busy = receiving;
    assign overrun_error = overrun;
    assign frame_error = framing;
endmodule
